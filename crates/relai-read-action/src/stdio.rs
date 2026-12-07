//! Same-connection, bounded private Read resources. The grant and ledger are
//! permanently paired by StdioReadSession; capabilities are never persisted.
use crate::ReadGrant;
mod png_container;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub const ARTIFACT_PREFIX: &str = "relai://artifact/";
const READ: &str = crate::NAME;
pub const ARTIFACT_UNAVAILABLE: &str = "File resource unavailable.";
const CHANGED: &str = "File resource changed. Request a fresh relai_read asResource link.";
const MAX_ISSUED: usize = 8;
pub(crate) const MIME_PNG: &str = "image/png";
pub(crate) const MAX_BYTES: usize = crate::MAX_TEXT_PER_CALL;
const RESPONSE_BYTES: usize = 160 * 1024;
const TTL: Duration = Duration::from_secs(10 * 60);

pub(crate) fn mime(path: &str) -> Option<&'static str> {
    // Reuse the more restrictive navigation policy, not only the legacy exact
    // text reader's predicate. No active document or arbitrary binary content.
    if !crate::ordinary_navigation_label(path) {
        return None;
    }
    let leaf = path.rsplit('/').next()?;
    let (stem, ext) = leaf.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    match ext.to_ascii_lowercase().as_str() {
        "txt" => Some("text/plain"),
        "md" => Some("text/markdown"),
        "csv" => Some("text/csv"),
        "json" => Some("application/json"),
        "png" => Some(MIME_PNG),
        _ => None,
    }
}

pub(crate) fn valid_snapshot(mime: &str, data: &[u8]) -> bool {
    data.len() <= MAX_BYTES
        && if mime == MIME_PNG {
            png_container::checked(data)
        } else {
            !data.contains(&0) && std::str::from_utf8(data).is_ok()
        }
}

struct Receipt {
    path: String,
    mime: &'static str,
    size: usize,
    sha256: [u8; 32],
    deadline: Instant,
}

#[derive(Default)]
struct Ledger {
    by_token: BTreeMap<String, Receipt>,
}

impl Ledger {
    fn prune(&mut self, now: Instant) {
        self.by_token.retain(|_, entry| now < entry.deadline);
    }

    fn issue(&mut self, grant: &ReadGrant, args: &Map<String, Value>) -> Option<Value> {
        if !valid_issue_arguments(args)
            || !args
                .get("workspace")
                .and_then(Value::as_str)
                .is_some_and(|alias| grant.alias() == alias)
            || args.get("asResource") != Some(&Value::Bool(true))
            || !grant.has_stdio_file_resource_candidate()
        {
            return None;
        }
        let [path] = args.get("paths")?.as_array()?.as_slice() else {
            return None;
        };
        let now = Instant::now();
        self.prune(now);
        if self.by_token.len() >= MAX_ISSUED {
            return None;
        }
        let (path, mime, bytes) = grant.stdio_file_resource_snapshot(path.as_str()?)?;
        let name = path.rsplit('/').next()?;
        let digest = Sha256::digest(&bytes);
        let digest_hex = format!("{digest:x}");
        let sha256 = digest.into();
        let size = bytes.len();
        let deadline = Instant::now().checked_add(TTL)?;
        let expires = relai_config_domain::epoch_millis()
            .ok()?
            .checked_add(TTL.as_millis() as u64)?;
        let expires = format_expiry(expires)?;
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).ok()?;
        let token = URL_SAFE_NO_PAD.encode(entropy);
        if self.by_token.contains_key(&token) {
            return None;
        }
        let uri = format!("{ARTIFACT_PREFIX}{token}");
        let alias = grant.alias();
        let kind = if mime == MIME_PNG { "PNG" } else { "text" };
        let link = json!({"type":"resource_link","uri":uri,"name":name,"mimeType":mime,"size":size,
            "description":format!("Private exact {kind} file from {alias}; valid only in this local stdio process.")});
        let item = json!({"type":"artifact","path":path,"sha256":digest_hex,
            "bytes":size,"mimeType":mime,"name":name,"expiresAt":expires,"resourceUri":uri});
        let result = json!({
            "content":[{"type":"text","text":"Rel.AI operation succeeded. A private exact-file resource is available on this stdio connection."},link],
            "structuredContent":{"ok":true,"workspace":alias,"items":[item],"resourceLink":link,
                "skipped":[],"requestedCount":1,"returnedCount":1},"isError":false
        });
        self.by_token.insert(
            token,
            Receipt {
                path: path.to_owned(),
                mime,
                size,
                sha256,
                deadline,
            },
        );
        Some(result)
    }

    fn redeem(&mut self, grant: &ReadGrant, uri: &str) -> Result<Value, &'static str> {
        let token = uri
            .strip_prefix(ARTIFACT_PREFIX)
            .ok_or(ARTIFACT_UNAVAILABLE)?;
        if token.len() != 43
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(ARTIFACT_UNAVAILABLE);
        }
        self.prune(Instant::now());
        let receipt = self.by_token.get(token).ok_or(ARTIFACT_UNAVAILABLE)?;
        let (path, mime, bytes) = grant
            .stdio_file_resource_snapshot(&receipt.path)
            .ok_or(ARTIFACT_UNAVAILABLE)?;
        if path != receipt.path || mime != receipt.mime {
            return Err(ARTIFACT_UNAVAILABLE);
        }
        if !identity_matches(receipt, &bytes) {
            // Only a live receipt whose exact text snapshot is still safe
            // can carry a recovery hint. Retain the existing binary refusal
            // and never return either version's data here.
            return Err(if mime == MIME_PNG {
                ARTIFACT_UNAVAILABLE
            } else {
                CHANGED
            });
        }
        let blob = STANDARD.encode(&bytes);
        let response = json!({"contents":[{"uri":uri,"mimeType":mime,"blob":blob}]});
        (serde_json::to_vec(&response)
            .map_err(|_| ARTIFACT_UNAVAILABLE)?
            .len()
            <= RESPONSE_BYTES)
            .then_some(response)
            .ok_or(ARTIFACT_UNAVAILABLE)
    }
}

fn valid_issue_arguments(args: &Map<String, Value>) -> bool {
    args.keys().all(|key| {
        matches!(
            key.as_str(),
            "workspace" | "paths" | "asResource" | "guidanceMode"
        )
    }) && args
        .get("guidanceMode")
        .is_none_or(|value| value.as_str() == Some("none"))
}

fn identity_matches(receipt: &Receipt, data: &[u8]) -> bool {
    if data.len() != receipt.size {
        return false;
    }
    let digest: [u8; 32] = Sha256::digest(data).into();
    bool::from(receipt.sha256.ct_eq(&digest))
}

fn format_expiry(millis: u64) -> Option<String> {
    let sec = libc::time_t::try_from(millis / 1000).ok()?;
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: gmtime_r reads one initialized time_t and only the success case
    // permits reading its output, which is backed by valid storage.
    let tm = unsafe {
        if libc::gmtime_r(&sec, out.as_mut_ptr()).is_null() {
            return None;
        }
        out.assume_init()
    };
    let year = tm.tm_year.checked_add(1900)?;
    if !(1970..=9999).contains(&year) {
        return None;
    }
    Some(format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        millis % 1000
    ))
}

fn add_artifact_to_tool(read: &mut Value, allows_png: bool) {
    let legacy = read["inputSchema"].clone();
    let mut fields = legacy["properties"].clone();
    fields["asResource"] = if allows_png {
        json!({"type":"boolean","description":"True: private same-stdio-process exact text or checked-PNG artifact. False: ordinary text read."})
    } else {
        json!({"type":"boolean","description":"True: private same-stdio-process exact text artifact. False: ordinary text read."})
    };
    let resource = json!({"type":"object","required":["workspace","paths","asResource"],"additionalProperties":false,
        "properties":{"workspace":fields["workspace"],"paths":{
            "type":"array","minItems":1,"maxItems":1,"items":fields["paths"]["items"]},
            "asResource":{"type":"boolean","const":true},
            "guidanceMode":{"type":"string","const":"none"}}});
    read["inputSchema"] = json!({"type":"object","required":["workspace"],"additionalProperties":false,
        "properties":fields,"oneOf":[legacy,resource]});
    if let Some(description) = read["description"].as_str() {
        let description = description.replace(
            "No direct filesystem, artifact, output spill",
            "No direct filesystem, output spill",
        );
        let scope = if allows_png {
            "An explicitly granted .png up to 96 KiB with a checked small static RGB/RGBA container, without metadata or a trailer, may also be redeemed as exact bytes. Compressed pixels are not rendered or validated here. No other binary type, HTTP, persistent link, or line selection."
        } else {
            "No binary, HTTP, persistent link, or line selection."
        };
        read["description"] = json!(format!(
            "{description} Local stdio also supports asResource:true for one already-granted .txt/.md/.csv/.json file with valid NUL-free UTF-8 up to 96 KiB. The inert guidanceMode:none option is accepted. Follow the returned private resource link during this same stdio process only. {scope}"
        ));
    }
}

fn artifact_template_page() -> Value {
    // Tagged 1.3.0 generic schema. This does not inspect the grant's files,
    // enumerate the ledger, or turn the placeholder into a redeemable URI.
    json!({"resourceTemplates":[{
        "uriTemplate":"relai://artifact/{token}",
        "name":"Rel.AI Artifact",
        "description":"Private principal- and workspace-bound artifact returned by relai_read asResource.",
        "mimeType":"application/octet-stream"
    }]})
}

impl ReadGrant {
    fn has_stdio_file_resource_candidate(&self) -> bool {
        crate::eligible_resource_alias(self.alias())
            && self.paths().iter().any(|path| mime(path).is_some())
    }

    fn has_stdio_png_resource_candidate(&self) -> bool {
        crate::eligible_resource_alias(self.alias())
            && self.paths().iter().any(|path| mime(path) == Some(MIME_PNG))
    }

    /// Only an exact already-held safe file selector can be turned into bytes.
    /// Return the immutable grant-owned label, not a reconstructed path.
    fn stdio_file_resource_snapshot(
        &self,
        requested: &str,
    ) -> Option<(&str, &'static str, Vec<u8>)> {
        let exact = self.paths().get(requested)?.as_str();
        let mime = mime(exact)?;
        let bytes = self.read(exact).ok()?;
        if !valid_snapshot(mime, &bytes) {
            return None;
        }
        Some((exact, mime, bytes))
    }
}

/// Per-connection Read state. Never reuse across connections or principals.
pub struct StdioReadSession<'grant> {
    grant: &'grant ReadGrant,
    ledger: Ledger,
}
impl<'grant> StdioReadSession<'grant> {
    pub fn new(grant: &'grant ReadGrant) -> Self {
        Self {
            grant,
            ledger: Ledger::default(),
        }
    }
    pub fn has_artifacts(&self) -> bool {
        self.grant.has_stdio_file_resource_candidate()
    }
    pub fn templates(&self) -> Value {
        if self.has_artifacts() {
            artifact_template_page()
        } else {
            json!({"resourceTemplates":[]})
        }
    }
    pub fn tool(&self) -> Value {
        let mut tool = self.grant.file_tool(false);
        self.decorate_file_tool(&mut tool);
        tool
    }
    /// The transport can add its invocation metadata to the unadorned file
    /// descriptor before these two mutually exclusive stdio-only branches.
    pub fn decorate_file_tool(&self, tool: &mut Value) {
        if tool["name"] != READ {
            return;
        }
        if self.has_artifacts() {
            add_artifact_to_tool(tool, self.grant.has_stdio_png_resource_candidate());
        }
        self.grant.add_stdio_project_skill(tool);
    }
    pub fn call(&mut self, args: &Map<String, Value>) -> Result<Value, &'static str> {
        if !args.contains_key("skill") && args.get("asResource") == Some(&Value::Bool(true)) {
            let args = self
                .grant
                .admit_workspace(args)
                .ok_or(ARTIFACT_UNAVAILABLE)?;
            self.ledger
                .issue(self.grant, &args)
                .ok_or(ARTIFACT_UNAVAILABLE)
        } else {
            self.grant.call(args, false)
        }
    }
    pub fn redeem(&mut self, uri: &str) -> Result<Value, &'static str> {
        self.ledger.redeem(self.grant, uri)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_artifact_accepts_only_explicitly_disabled_or_omitted_guidance() {
        assert!(valid_issue_arguments(
            json!({"workspace":"w","paths":["a.md"],"asResource":true})
                .as_object()
                .unwrap()
        ));
        assert!(valid_issue_arguments(
            json!({"workspace":"w","paths":["a.md"],"asResource":true,"guidanceMode":"none"})
                .as_object()
                .unwrap()
        ));
        for disallowed in [
            json!({"guidanceMode":"compact"}),
            json!({"guidanceMode":"full"}),
            json!({"guidanceMode":null}),
            json!({"guidanceMode":false}),
            json!({"guidanceMode":"NONE"}),
            json!({"guidanceMode":"none","maxBytes":1000}),
            json!({"guidanceMode":"none","startLine":1}),
            json!({"guidanceMode":"none","outputRef":"x"}),
        ] {
            assert!(!valid_issue_arguments(disallowed.as_object().unwrap()));
        }
    }

    #[test]
    fn admits_only_checked_png_or_text_labels_and_rejects_private_labels() {
        assert_eq!(mime("docs/notes.MD"), Some("text/markdown"));
        assert_eq!(mime("notes.json"), Some("application/json"));
        assert_eq!(mime("docs/diagram.PNG"), Some(MIME_PNG));
        for p in [
            "notes.html",
            "notes.zip",
            "notes.svg",
            ".relai/diagram.png",
            "notes.jpg",
            "docs/.relai/private.txt",
            ".env",
            "docs/credentials/key.txt",
            "../notes.txt",
            ".txt",
            "docs/note.txt/",
        ] {
            assert_eq!(mime(p), None, "{p}");
        }
    }

    #[test]
    fn issuance_is_opaque_bounded_and_not_redeemable_in_a_second_ledger() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("note.txt");
        std::fs::write(&file, b"exact data").unwrap();
        std::fs::write(temp.path().join("ungranted.txt"), b"wrong data").unwrap();
        let grant = ReadGrant::new("owned", temp.path(), vec!["note.txt".into()]).unwrap();
        let mut ledger = Ledger::default();
        let args = json!({"workspace":"owned","asResource":true,"paths":["note.txt"]});
        for wrong in [
            json!({"workspace":"other","asResource":true,"paths":["note.txt"]}),
            json!({"workspace":"owned","asResource":true,"paths":["ungranted.txt"]}),
            json!({"workspace":"owned","asResource":true,"paths":["note.txt"],"startLine":1}),
        ] {
            assert!(ledger.issue(&grant, wrong.as_object().unwrap()).is_none());
        }
        assert!(ledger.by_token.is_empty());
        let issued = ledger.issue(&grant, args.as_object().unwrap()).unwrap();
        let token = &issued["content"][1]["uri"];
        let uri = token.as_str().unwrap();
        assert!(uri.starts_with(ARTIFACT_PREFIX));
        assert_eq!(uri.len(), ARTIFACT_PREFIX.len() + 43);
        assert_eq!(
            issued["structuredContent"]["items"][0]["resourceUri"],
            *token
        );
        assert_eq!(
            issued["structuredContent"]["items"][0]["mimeType"],
            "text/plain"
        );
        assert!(!issued.to_string().contains("exact data"));
        let other = &mut Ledger::default();
        assert_eq!(other.redeem(&grant, uri), Err(ARTIFACT_UNAVAILABLE));
        let body = ledger.redeem(&grant, uri).unwrap();
        let decoded = STANDARD
            .decode(body["contents"][0]["blob"].as_str().unwrap())
            .unwrap();
        assert_eq!(decoded, b"exact data");
        for _ in 1..MAX_ISSUED {
            let next = ledger.issue(&grant, args.as_object().unwrap()).unwrap();
            assert_ne!(next["content"][1]["uri"], *token);
        }
        assert_eq!(ledger.by_token.len(), MAX_ISSUED);
        assert!(ledger.issue(&grant, args.as_object().unwrap()).is_none());
        assert_eq!(
            ledger.redeem(&grant, &format!("{uri}?")),
            Err(ARTIFACT_UNAVAILABLE)
        );
        std::fs::write(&file, b"other data").unwrap(); // Equal byte length, unequal digest.
        assert_eq!(ledger.redeem(&grant, uri), Err(CHANGED));
    }

    #[test]
    fn receipt_expiry_generation_and_equal_length_bytes_are_exact() {
        assert_eq!(format_expiry(1_000).unwrap(), "1970-01-01T00:00:01.000Z");
        let now = Instant::now();
        let entry = Receipt {
            path: "note.txt".into(),
            mime: "text/plain",
            size: 4,
            sha256: Sha256::digest(b"note").into(),
            deadline: now,
        };
        assert!(identity_matches(&entry, b"note"));
        assert!(!identity_matches(&entry, b"Note"));
        assert!(!identity_matches(&entry, b"longer"));
        let mut ledger = Ledger::default();
        ledger.by_token.insert("expired".into(), entry);
        ledger.prune(now);
        assert!(ledger.by_token.is_empty());
    }
    #[test]
    fn artifact_template_is_static() {
        let list = artifact_template_page();
        let rows = list["resourceTemplates"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["uriTemplate"], "relai://artifact/{token}");
        assert_eq!(rows[0].as_object().unwrap().len(), 4);
        assert_eq!(rows[0]["mimeType"], "application/octet-stream");
        assert!(list.get("nextCursor").is_none());
    }
}
