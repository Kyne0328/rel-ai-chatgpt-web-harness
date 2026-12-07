//! Private, finite exact-file artifact capability for one owner-selected stdio
//! process. No connector, template enumeration, persisted key/state or body cache.
#[path = "stdio_png_container.rs"]
mod png_container;
#[path = "stdio_project_skill.rs"]
pub(crate) mod project_skill;
use super::{ReadGrant, dispatch_with_mode, error, server_metadata, validate_stdio};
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

const PREFIX: &str = "relai://artifact/";
const READ: &str = crate::released_read::NAME;
const FAILURE: &str = "File resource unavailable.";
const CHANGED: &str = "File resource changed. Request a fresh relai_read asResource link.";
const MAX_ISSUED: usize = 8;
pub(crate) const MIME_PNG: &str = "image/png";
pub(crate) const MAX_BYTES: usize = crate::released_read::MAX_TEXT_PER_CALL;
const RESPONSE_BYTES: usize = 160 * 1024;
const TTL: Duration = Duration::from_secs(10 * 60);

pub(crate) fn mime(path: &str) -> Option<&'static str> {
    // Reuse the more restrictive navigation policy, not only the legacy exact
    // text reader's predicate. No active document or arbitrary binary content.
    if !crate::released_read::ordinary_navigation_label(path) {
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
                .is_some_and(|alias| grant.is_workspace(alias))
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
        let expires = crate::onboarding::epoch_millis()
            .ok()?
            .checked_add(TTL.as_millis() as u64)?;
        let expires = format_expiry(expires)?;
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).ok()?;
        let token = URL_SAFE_NO_PAD.encode(entropy);
        if self.by_token.contains_key(&token) {
            return None;
        }
        let uri = format!("{PREFIX}{token}");
        let alias = grant.released_workspace_alias();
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
        let token = uri.strip_prefix(PREFIX).ok_or(FAILURE)?;
        if token.len() != 43
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(FAILURE);
        }
        self.prune(Instant::now());
        let receipt = self.by_token.get(token).ok_or(FAILURE)?;
        let (path, mime, bytes) = grant
            .stdio_file_resource_snapshot(&receipt.path)
            .ok_or(FAILURE)?;
        if path != receipt.path || mime != receipt.mime {
            return Err(FAILURE);
        }
        if !identity_matches(receipt, &bytes) {
            // Only a live receipt whose exact text snapshot is still safe
            // can carry a recovery hint. Retain the existing binary refusal
            // and never return either version's data here.
            return Err(if mime == MIME_PNG { FAILURE } else { CHANGED });
        }
        let blob = STANDARD.encode(&bytes);
        let response = json!({"contents":[{"uri":uri,"mimeType":mime,"blob":blob}]});
        (serde_json::to_vec(&response).map_err(|_| FAILURE)?.len() <= RESPONSE_BYTES)
            .then_some(response)
            .ok_or(FAILURE)
    }
}

fn valid_issue_arguments(args: &Map<String, Value>) -> bool {
    args.keys().all(|key| {
        matches!(key.as_str(), "workspace" | "paths" | "asResource" | "guidanceMode")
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

fn postprocess_catalog(list: &mut Value, allows_png: bool) {
    let Some(read) = list["result"]["tools"]
        .as_array_mut()
        .and_then(|tools| tools.iter_mut().find(|tool| tool["name"] == READ))
    else {
        return;
    };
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

fn valid_template_params(params: &Value) -> bool {
    // The released SDK ignores a string cursor for this one-page catalog.
    // No extra selector can switch scope or express a resource URI here.
    valid_params(params, &["cursor"]) && params.get("cursor").is_none_or(Value::is_string)
}

fn valid_params(params: &Value, expected: &[&str]) -> bool {
    params.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|k| k == "_meta" || expected.contains(&k.as_str()))
    })
}

/// The released modern stdio channel stops treating a missing envelope as
/// an opening protocol-negotiation error after a valid non-discovery request.
/// This stronger refusal does not authorize the request, nor any future one.
fn admitted_missing_envelope(message: &Value, admitted: bool) -> Option<Value> {
    use super::{CAPS_KEY, INFO_KEY, VERSION_KEY};
    use crate::protocol::{VERSION, validate_request};
    if !admitted
        || !matches!(
            message["method"].as_str(),
            Some(
                "server/discover"
                    | "tools/list"
                    | "tools/call"
                    | "resources/list"
                    | "resources/read"
            )
        )
    {
        return None;
    }
    let crate::protocol::Envelope::Request(id) = validate_request(message).ok()? else {
        return None;
    };
    if let Some(meta) = message["params"].get("_meta") {
        let fields = meta.as_object()?;
        if [VERSION_KEY, CAPS_KEY, INFO_KEY]
            .iter()
            .any(|key| fields.contains_key(*key))
        {
            // Partial, invalid, or unsupported-version claims retain the
            // current fail-closed detailed validator; never pick an era here.
            return None;
        }
    }
    let reason = format!(
        "Request is missing the required _meta envelope for protocol revision {VERSION} ({VERSION_KEY}, {CAPS_KEY})"
    );
    Some(error(id, -32602, &reason, None))
}

// The tagged modern stdio dispatcher rejects these unsupported metadata methods
// before reading per-call metadata on an already negotiated channel. Only
// change the denial reply; never forward an unvalidated request to a handler.
fn admitted_unsupported_metadata_method(message: &Value, admitted: bool) -> Option<Value> {
    if !admitted || !matches!(message["method"].as_str(), Some("ping" | "prompts/list")) {
        return None;
    }
    if message["params"]
        .get("_meta")
        .is_some_and(|meta| !meta.is_object())
    {
        return None;
    }
    let crate::protocol::Envelope::Request(id) = crate::protocol::validate_request(message).ok()?
    else {
        return None;
    };
    Some(error(id, -32601, "Method not found", None))
}

// Mirror the stock opening diagnosis, not its negotiation behavior. Only an
// already-refused ordinary discovery with a small date-shaped token gains
// the typed field. This function cannot admit a request or alter the channel.
fn annotate_refused_opening_discovery_version(
    message: &Value,
    admitted: bool,
    response: &mut Value,
) {
    use super::{INFO_KEY, VERSION_KEY};
    if admitted
        || message["method"] != "server/discover"
        || response["error"]["code"] != -32022
    {
        return;
    }
    let meta = &message["params"]["_meta"];
    let Some(requested) = meta[VERSION_KEY].as_str() else {
        return;
    };
    let [a, b, c, d, b'-', e, f, b'-', g, h] = requested.as_bytes() else {
        return;
    };
    if ![a, b, c, d, e, f, g, h].into_iter().all(u8::is_ascii_digit)
        || ["name", "version"].iter().any(|key| {
            meta[INFO_KEY][*key]
                .as_str()
                .is_none_or(|name| name.trim().is_empty())
        })
    {
        return;
    }
    if let Some(data) = response
        .get_mut("error")
        .and_then(|e| e.get_mut("data"))
        .and_then(Value::as_object_mut)
    {
        data.entry("requested")
            .or_insert_with(|| Value::String(requested.into()));
    }
}

/// Kept by the normal stdio loop. The grant never changes and no ledger state
/// belongs to the shared read grant, HTTP connector, or request client metadata.
pub struct StdioFileResources<'a> {
    grant: Option<&'a ReadGrant>,
    ledger: Ledger,
    modern_admitted: bool,
}

impl<'a> StdioFileResources<'a> {
    pub fn new(grant: Option<&'a ReadGrant>) -> Self {
        Self {
            grant,
            ledger: Ledger::default(),
            modern_admitted: false,
        }
    }

    pub fn dispatch(&mut self, message: &Value, cfg: &Value) -> Option<Value> {
        let id = match validate_stdio(message) {
            Ok(Some(id)) => id,
            Ok(None) => return None,
            Err(mut response) => {
                return admitted_unsupported_metadata_method(message, self.modern_admitted)
                    .or_else(|| admitted_missing_envelope(message, self.modern_admitted))
                    .or_else(|| {
                        annotate_refused_opening_discovery_version(
                            message,
                            self.modern_admitted,
                            &mut response,
                        );
                        Some(response)
                    });
            }
        };
        if message["method"] != "server/discover" {
            self.modern_admitted = true;
        }
        let params = &message["params"];
        let result = match message["method"].as_str() {
            Some("tools/call")
                if params["name"] == READ && params["arguments"].get("skill").is_some() =>
            {
                let result = self
                    .grant
                    .filter(|_| valid_params(params, &["name", "arguments"]))
                    .and_then(|grant| grant.stdio_project_skill(params["arguments"].as_object()?));
                if result.is_none() {
                    return Some(error(id, -32602, "Project skill unavailable.", None));
                }
                result
            }
            Some("tools/call")
                if params["name"] == READ && params["arguments"]["asResource"] == true =>
            {
                self.grant
                    .filter(|_| valid_params(params, &["name", "arguments"]))
                    .and_then(|grant| self.ledger.issue(grant, params["arguments"].as_object()?))
            }
            Some("resources/read")
                if params["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.starts_with(PREFIX)) =>
            {
                let Some(grant) = self.grant.filter(|_| valid_params(params, &["uri"])) else {
                    return Some(error(id, -32602, FAILURE, None));
                };
                match self.ledger.redeem(grant, params["uri"].as_str()?) {
                    Ok(value) => Some(value),
                    Err(problem) => return Some(error(id, -32602, problem, None)),
                }
            }
            Some("resources/templates/list")
                if self
                    .grant
                    .is_some_and(ReadGrant::has_stdio_file_resource_candidate) =>
            {
                if !valid_template_params(params) {
                    return Some(error(
                        id,
                        -32602,
                        "Invalid resource template parameters.",
                        None,
                    ));
                }
                Some(artifact_template_page())
            }
            // Ordinary clients independently enumerate fixed resources and
            // templates. No eligible artifact grant means a successfully empty
            // page, not an unsupported protocol method. No flags, files, or
            // ledger entries are inspected by this branch.
            Some("resources/templates/list") if valid_template_params(params) => {
                Some(json!({"resourceTemplates":[]}))
            }
            Some("tools/list") => {
                let mut previous = dispatch_with_mode(message, cfg, id, self.grant, true, false)?;
                if let Some(grant) = self
                    .grant
                    .filter(|grant| grant.has_stdio_file_resource_candidate())
                {
                    postprocess_catalog(&mut previous, grant.has_stdio_png_resource_candidate());
                }
                if self
                    .grant
                    .is_some_and(ReadGrant::has_stdio_project_skill_candidate)
                    && let Some(read_tool) = previous["result"]["tools"]
                        .as_array_mut()
                        .and_then(|tools| tools.iter_mut().find(|tool| tool["name"] == READ))
                {
                    project_skill::advertise(read_tool);
                }
                return Some(previous);
            }
            _ => return dispatch_with_mode(message, cfg, id, self.grant, true, false),
        };
        Some(match result {
            Some(mut value) => {
                value["resultType"] = json!("complete");
                value["ttlMs"] = json!(0);
                value["cacheScope"] = json!("private");
                value["_meta"] = server_metadata(true);
                json!({"jsonrpc":"2.0","id":id,"result":value})
            }
            None => error(id, -32602, FAILURE, None),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_artifact_accepts_only_explicitly_disabled_or_omitted_guidance() {
        assert!(valid_issue_arguments(json!({"workspace":"w","paths":["a.md"],"asResource":true}).as_object().unwrap()));
        assert!(valid_issue_arguments(json!({"workspace":"w","paths":["a.md"],"asResource":true,"guidanceMode":"none"}).as_object().unwrap()));
        for disallowed in [
            json!({"guidanceMode":"compact"}), json!({"guidanceMode":"full"}),
            json!({"guidanceMode":null}), json!({"guidanceMode":false}),
            json!({"guidanceMode":"NONE"}), json!({"guidanceMode":"none","maxBytes":1000}),
            json!({"guidanceMode":"none","startLine":1}), json!({"guidanceMode":"none","outputRef":"x"}),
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
        let cfg = json!({"workspaces":{"owned":{"path":temp.path()}}});
        let grant = ReadGrant::new(&cfg, "owned", vec!["note.txt".into()]).unwrap();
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
        assert!(uri.starts_with(PREFIX));
        assert_eq!(uri.len(), PREFIX.len() + 43);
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
        assert_eq!(other.redeem(&grant, uri), Err(FAILURE));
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
        assert_eq!(ledger.redeem(&grant, &format!("{uri}?")), Err(FAILURE));
        std::fs::write(&file, b"other data").unwrap(); // Equal byte length, unequal digest.
        assert_eq!(ledger.redeem(&grant, uri), Err(CHANGED));
    }

    #[test]
    fn missing_envelope_refusal_is_private_pinned_stdio_only() {
        let meta = json!({super::super::VERSION_KEY:crate::protocol::VERSION,
            super::super::INFO_KEY:{"name":"fixture","version":"1"},super::super::CAPS_KEY:{}});
        let mut session = StdioFileResources::new(None);
        let bare = json!({"jsonrpc":"2.0","id":"old","method":"tools/list"});
        let call = |s: &mut StdioFileResources<'_>, q: &Value| s.dispatch(q, &json!({})).unwrap();
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta}})
            )
            .get("result")
            .is_some()
        );
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        let mut unknown = meta.clone();
        unknown[super::super::VERSION_KEY] = json!("2099-01-01");
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":unknown}})
            )["error"]["code"],
            -32022
        );
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":meta}})
            )["result"]["tools"],
            json!([])
        );
        let denied = call(&mut session, &bare);
        assert_eq!(denied["id"], "old");
        assert_eq!(denied["error"]["code"], -32602);
        assert!(denied.get("result").is_none());
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":unknown}})
            )["error"]["code"],
            -32022
        );
        assert_eq!(
            call(&mut StdioFileResources::new(None), &bare)["error"]["code"],
            -32022
        );
    }

    #[test]
    fn admitted_ping_and_prompts_list_only_change_static_denials() {
        let mut session = StdioFileResources::new(None);
        let cfg = json!({});
        let create = |method: &str, id: Value, params: Value| {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        };
        let meta = json!({super::super::VERSION_KEY:crate::protocol::VERSION,
            super::super::INFO_KEY:{"name":"fixture","version":"1"},super::super::CAPS_KEY:{}});
        let call = |s: &mut StdioFileResources<'_>, q: &Value| s.dispatch(q, &cfg).unwrap();
        let bare = create("ping", json!("probe"), json!({}));
        let new_modern = |method: &str| create(method, json!(1), json!({"_meta":meta}));
        let not_found = |id: Value| error(&id, -32601, "Method not found", None);
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert!(call(&mut session, &new_modern("server/discover"))["result"].is_object());
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert_eq!(call(&mut session, &new_modern("prompts/list")), not_found(json!(1)));
        assert_eq!(call(&mut session, &bare), not_found(json!("probe")));
        for params in [
            json!({}),
            json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"1999-03-03"}}),
            json!({"_meta":{"io.modelcontextprotocol/clientCapabilities":[]}}),
        ] {
            let query = create("prompts/list", json!(2), params);
            assert_eq!(call(&mut session, &query), not_found(json!(2)));
        }
        let notification = json!({"jsonrpc":"2.0","method":"ping"});
        assert!(session.dispatch(&notification, &cfg).is_none());
        assert_eq!(
            call(&mut session, &create("ping", Value::Null, json!({})))["error"]["code"],
            -32600
        );
        assert_eq!(
            call(&mut session, &create("ping", json!(3), json!([])))["error"]["code"],
            -32602
        );
        for method in ["tools/list", "resources/list", "resources/read"] {
            let query = create(method, json!(4), json!({}));
            assert_eq!(call(&mut session, &query)["error"]["code"], -32602);
        }
        let unsupported = create("unrecognized", json!(5), json!({}));
        assert_eq!(call(&mut session, &unsupported)["error"]["code"], -32022);
        assert_eq!(
            call(&mut StdioFileResources::new(None), &bare)["error"]["code"],
            -32022
        );
    }

    #[test]
    fn opening_version_diagnosis_changes_only_the_selected_refusal_data() {
        use super::super::{CAPS_KEY, INFO_KEY, VERSION_KEY};
        let cfg = json!({});
        let mut stdio = StdioFileResources::new(None);
        let mut request = json!({"jsonrpc":"2.0", "id":"opening", "method":"server/discover",
            "params":{"_meta":{VERSION_KEY:"2025-11-25",CAPS_KEY:{},
                INFO_KEY:{"name":"version-fixture","version":"1"}}}});
        let plain = validate_stdio(&request).unwrap_err();
        let mut expected = plain.clone();
        expected["error"]["data"]["requested"] = json!("2025-11-25");
        assert_eq!(stdio.dispatch(&request, &cfg), Some(expected));
        assert!(!stdio.modern_admitted);
        let prior = request.clone();
        let mut no_data = error(&json!("opening"), -32022, "existing refusal", None);
        let original = no_data.clone();
        annotate_refused_opening_discovery_version(&prior, false, &mut no_data);
        assert_eq!(no_data, original);
        for invalid in [
            json!(""),
            json!("not a revision"),
            json!("2025-1-25"),
            json!("2025-11-25\n"),
            json!("２０２５-11-25"),
            json!("2".repeat(129)),
            json!(20251125),
            Value::Null,
        ] {
            request["params"]["_meta"][VERSION_KEY] = invalid;
            let unaltered = validate_stdio(&request).unwrap_err();
            assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        }
        request = prior.clone();
        request["params"]["_meta"][INFO_KEY]["name"] = json!("");
        let unaltered = validate_stdio(&request).unwrap_err();
        assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        request = prior.clone();
        request["method"] = json!("resources/list");
        let unaltered = validate_stdio(&request).unwrap_err();
        assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        request["params"]["_meta"][VERSION_KEY] = json!(crate::protocol::VERSION);
        assert!(stdio.dispatch(&request, &cfg).unwrap()["result"].is_object());
        assert!(stdio.modern_admitted);
        assert_eq!(stdio.dispatch(&prior, &cfg), Some(plain));
    }

    #[test]
    fn template_page_is_static_and_rejects_selectors() {
        let list = artifact_template_page();
        let rows = list["resourceTemplates"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["uriTemplate"], "relai://artifact/{token}");
        assert_eq!(rows[0].as_object().unwrap().len(), 4);
        assert_eq!(rows[0]["mimeType"], "application/octet-stream");
        assert!(list.get("nextCursor").is_none());
        assert!(valid_template_params(&json!({"_meta":{}})));
        assert!(valid_template_params(
            &json!({"cursor":"one page only","_meta":{}})
        ));
        for args in [
            json!({"cursor":42}),
            json!({"cursor":null}),
            json!({"uri":"relai://artifact/{token}"}),
            json!({"workspace":"not a selector"}),
            json!({"paths":["no.txt"]}),
            json!(null),
        ] {
            assert!(!valid_template_params(&args), "{args}");
        }
    }

    #[test]
    fn no_grant_never_returns_a_contents_block() {
        let workspace = json!({});
        let mut session = StdioFileResources::new(None);
        let meta = json!({super::super::VERSION_KEY:crate::protocol::VERSION,
            super::super::INFO_KEY:{"name":"fixture","version":"1"},super::super::CAPS_KEY:{}});
        for method in ["resources/read", "tools/call"] {
            let params = if method == "resources/read" {
                json!({"uri":format!("{PREFIX}{}", "A".repeat(43)),"_meta":meta})
            } else {
                json!({"name":READ,"arguments":{"workspace":"one","asResource":true,"paths":["text.txt"]},"_meta":meta})
            };
            let wire = session
                .dispatch(
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                    &workspace,
                )
                .unwrap();
            assert_eq!(wire["error"]["code"], -32602);
            assert!(wire.get("result").is_none());
            assert!(!wire.to_string().contains(PREFIX));
        }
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
}
