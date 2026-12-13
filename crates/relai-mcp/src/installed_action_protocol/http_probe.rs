//! Public installed relai_validate:http. Only the already-authenticated host
//! has the configured URL and owns the existing fetch capability. The child
//! requests the next ordinal; it cannot name a host, request header or body.
//! Rust decides admission, redirect policy, what to read and the final result.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile, workspace};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, Read, Write},
    os::unix::fs::MetadataExt,
};

const DENIED: &str = "NATIVE_HTTP_PROBE_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MAX_REDIRECTS: u8 = 5;
const SAMPLE_MAX: usize = 64 * 1024;
const WINDOW: usize = 16 * 1024;
const FRAME_MAX: u64 = 24 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    root_identity: [String; 2],
    // Only these first two UTF-16 units affect the syntax check. The full
    // route stays with the principal's host, even for large public inputs.
    prefix: Vec<u16>,
    timeout_ms: Option<f64>,
}

impl LiveReadProfile {
    pub fn prepare_installed_http_probe(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "http"
            || scope.prefix.len() > 2
            || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    let selected =
                        workspace::resolve(config, &scope.workspace).map_err(|_| DENIED)?;
                    if selected.alias != scope.workspace {
                        return Err(DENIED);
                    }
                    let root = File::open(&selected.root).map_err(|_| DENIED)?;
                    let verify = || {
                        let held = root.metadata().map_err(|_| DENIED)?;
                        let now = selected.root.metadata().map_err(|_| DENIED)?;
                        if !held.is_dir()
                            || (held.dev(), held.ino()) != (now.dev(), now.ino())
                            || [held.dev().to_string(), held.ino().to_string()]
                                != scope.root_identity
                        {
                            return Err(DENIED);
                        }
                        Ok(())
                    };
                    verify()?;
                    channel.started()?;
                    let body = channel.http_probe(
                        &scope.workspace,
                        &scope.prefix,
                        timeout(scope.timeout_ms),
                    );
                    verify()?;
                    body
                })
            }),
        }))
    }
}

fn timeout(value: Option<f64>) -> u32 {
    value
        .filter(|v| v.is_finite())
        .unwrap_or(30_000.0)
        .clamp(1_000.0, 600_000.0) as u32
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    http_probe: Reply,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    ordinal: u8,
    observation: Observation,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Target {
        same: bool,
    },
    Headers {
        status: u16,
        location: bool,
        media: String,
    },
    Sample {
        data: String,
        done: bool,
    },
    Tail {
        bytes: u64,
    },
    Failed,
}

fn event_stream(media: &str) -> bool {
    let name = b"text/event-stream";
    let bytes = media.as_bytes();
    bytes
        .get(..name.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
        && bytes
            .get(name.len())
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
}

fn title(sample: &[u8]) -> String {
    // Match JS /i's ASCII tag names, after one non-fatal UTF-8 decode of
    // the exact byte prefix, including a possible split final code point.
    let text = String::from_utf8_lossy(sample);
    regex::Regex::new(r"(?i-u:<title)[^>]*>([^<]*)(?i-u:</title>)")
        .expect("fixed HTTP title pattern")
        .captures(&text)
        .map(|c| c[1].to_owned())
        .unwrap_or_default()
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    prefix: &[u16],
    timeout_ms: u32,
) -> ActionResult {
    let mut ordinal = 0u8;
    let mut exchange = |phase: &str, hop: u8| -> Result<Observation, &'static str> {
        let request = json!({"phase":phase,"hop":hop,"ordinal":ordinal,"timeoutMs":timeout_ms});
        let frame = json!({"version":VERSION,"requestId":id,"httpProbeRequest":request});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let mut bytes = Vec::new();
        let n = input
            .by_ref()
            .take(FRAME_MAX + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| DENIED)?;
        if n as u64 > FRAME_MAX || !bytes.ends_with(b"\n") {
            return Err(DENIED);
        }
        let reply: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
        if reply.version != VERSION || reply.request_id != id || reply.http_probe.ordinal != ordinal
        {
            return Err(DENIED);
        }
        ordinal = ordinal.checked_add(1).ok_or(DENIED)?;
        Ok(reply.http_probe.observation)
    };
    let invalid = |reason: &str| Ok(json!({"ok":false,"workspace":alias,"invalid":reason}));
    if prefix.is_empty() {
        return invalid("relai_validate action \"http\" requires route.");
    }
    if prefix[0] != u16::from(b'/') || prefix.get(1) == Some(&u16::from(b'/')) {
        return invalid(
            "relai_validate action \"http\" route must be a local path beginning with one '/'; absolute and protocol-relative URLs are not accepted.",
        );
    }
    let failure = |hop: u8, reason: &str| {
        Ok(json!({
            "ok":false,"workspace":alias,"hop":hop,"reachable":false,"error":reason
        }))
    };
    for hop in 0..=MAX_REDIRECTS {
        match exchange(if hop == 0 { "target" } else { "redirect" }, hop)? {
            Observation::Target { same: true } => (),
            Observation::Target { same: false } if hop == 0 => {
                return invalid(
                    "relai_validate action \"http\" route must resolve to the configured local Rel.AI origin.",
                );
            }
            Observation::Target { same: false } => {
                return failure(
                    hop,
                    "HTTP probe refused a redirect outside the configured local Rel.AI origin.",
                );
            }
            Observation::Failed => return failure(hop, "transport"),
            _ => return Err(DENIED),
        }
        let (status, location, media) = match exchange("get", hop)? {
            Observation::Headers {
                status,
                location,
                media,
            } if (100..=599).contains(&status) && media.len() <= 128 => (status, location, media),
            Observation::Failed => return failure(hop, "transport"),
            _ => return Err(DENIED),
        };
        if (300..400).contains(&status) && location {
            if hop == MAX_REDIRECTS {
                return failure(hop, "HTTP probe exceeded 5 redirects.");
            }
            continue;
        }
        let mut sample = Vec::new();
        let mut extra = 0;
        if !event_stream(&media) {
            loop {
                if sample.len() == SAMPLE_MAX {
                    match exchange("tail", hop)? {
                        Observation::Tail { bytes }
                            if bytes <= (1u64 << 53) - 1 - SAMPLE_MAX as u64 =>
                        {
                            extra = bytes
                        }
                        Observation::Failed => return failure(hop, "transport"),
                        _ => return Err(DENIED),
                    }
                    break;
                }
                match exchange("sample", hop)? {
                    Observation::Sample { data, done } => {
                        let chunk = STANDARD.decode(data).map_err(|_| DENIED)?;
                        if chunk.len() > WINDOW || (!done && chunk.len() != WINDOW) {
                            return Err(DENIED);
                        }
                        sample.extend_from_slice(&chunk);
                        if done {
                            break;
                        }
                    }
                    Observation::Failed => return failure(hop, "transport"),
                    _ => return Err(DENIED),
                }
            }
        }
        return Ok(json!({
            "ok":(200..300).contains(&status),"workspace":alias,"hop":hop,"reachable":true,
            "statusCode":status,"responseBytes":sample.len() as u64+extra,"title":title(&sample)
        }));
    }
    Err(DENIED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn target(same: bool) -> Value {
        json!({"kind":"target","same":same})
    }
    fn headers(status: u16, location: bool, media: &str) -> Value {
        json!({"kind":"headers","status":status,"location":location,"media":media})
    }
    fn sample(bytes: &[u8], done: bool) -> Value {
        json!({"kind":"sample","data":STANDARD.encode(bytes),"done":done})
    }
    fn fixture(route: &str, rows: Vec<Value>) -> (ActionResult, Vec<String>) {
        let mut input = Vec::new();
        for (i, observation) in rows.into_iter().enumerate() {
            let frame = json!({"version":VERSION,"requestId":"fixture","httpProbe":{"ordinal":i,"observation":observation}});
            writeln!(input, "{frame}").unwrap();
        }
        let mut output = Vec::new();
        let prefix: Vec<_> = route.encode_utf16().take(2).collect();
        let result = run(
            &mut Cursor::new(input),
            &mut output,
            "fixture",
            "project",
            &prefix,
            30000,
        );
        let phases = String::from_utf8(output)
            .unwrap()
            .lines()
            .enumerate()
            .map(|(i, line)| {
                let frame: Value = serde_json::from_str(line).unwrap();
                let request = &frame["httpProbeRequest"];
                assert_eq!(request.as_object().unwrap().len(), 4);
                assert_eq!(request["ordinal"], i);
                assert_eq!(request["timeoutMs"], 30000);
                request["phase"].as_str().unwrap().to_owned()
            })
            .collect();
        (result, phases)
    }

    #[test]
    fn local_path_only_and_no_redirect_to_other_origin() {
        for route in ["", "absolute", "//outside"] {
            let (result, phases) = fixture(route, vec![]);
            assert!(result.unwrap()["invalid"].is_string() && phases.is_empty());
        }
        let (result, phases) = fixture("/x", vec![target(false)]);
        assert!(result.unwrap()["invalid"].is_string());
        assert_eq!(phases, ["target"]);
        let (result, phases) = fixture(
            "/x",
            vec![target(true), headers(307, true, ""), target(false)],
        );
        assert_eq!(result.unwrap()["reachable"], false);
        assert_eq!(phases, ["target", "get", "redirect"]);
        let mut rows = Vec::new();
        for _ in 0..6 {
            rows.extend([target(true), headers(302, true, "")]);
        }
        let (result, phases) = fixture("/x", rows);
        assert_eq!(result.unwrap()["error"], "HTTP probe exceeded 5 redirects.");
        assert_eq!(phases.iter().filter(|p| p.as_str() == "get").count(), 6);
    }

    #[test]
    fn bounded_prefix_across_chunks_then_only_count_the_remainder() {
        let mut body = vec![b' '; WINDOW - 8];
        body.extend_from_slice("<TiTle>雪 &amp; é</TITLE>".as_bytes());
        body.resize(SAMPLE_MAX, b'x');
        let mut rows = vec![target(true), headers(200, false, "text/html")];
        rows.extend(body.chunks_exact(WINDOW).map(|v| sample(v, false)));
        rows.push(json!({"kind":"tail","bytes":1099511627776u64}));
        let (result, phases) = fixture("/large", rows);
        let reply = result.unwrap();
        assert_eq!(reply["title"], "雪 &amp; é");
        assert_eq!(reply["responseBytes"], 1099511627776u64 + SAMPLE_MAX as u64);
        assert_eq!(
            phases,
            [
                "target", "get", "sample", "sample", "sample", "sample", "tail"
            ]
        );
    }

    #[test]
    fn event_stream_is_reachable_without_waiting_for_a_body_and_errors_keep_status() {
        let (result, phases) = fixture(
            "/events",
            vec![
                target(true),
                headers(200, false, "TEXT/EVENT-STREAM; charset=utf8"),
            ],
        );
        assert_eq!(result.unwrap()["responseBytes"], 0);
        assert_eq!(phases, ["target", "get"]);
        let reply = fixture(
            "/missing",
            vec![
                target(true),
                headers(404, true, "text/event-streaming"),
                sample(b"<title>x</title>", true),
            ],
        )
        .0
        .unwrap();
        assert_eq!(reply["title"], "x");
        assert_eq!(reply["statusCode"], 404);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["reachable"], true);
        assert_eq!(
            [
                timeout(None),
                timeout(Some(2.)),
                timeout(Some(9971.9)),
                timeout(Some(1e8))
            ],
            [30000, 1000, 9971, 600000]
        );
    }

    #[test]
    fn malformed_or_reused_authority_and_oversized_samples_never_publish() {
        for bad in [
            sample(&[0; WINDOW + 1], true),
            sample(b"short", false),
            json!({"kind":"tail","bytes":0}),
        ] {
            let (result, _) = fixture("/x", vec![target(true), headers(200, false, ""), bad]);
            assert_eq!(result.unwrap_err(), DENIED);
        }
        for (id, ordinal) in [("wrong", 0), ("fixture", 1)] {
            let frame = json!({"version":VERSION,"requestId":id,"httpProbe":{"ordinal":ordinal,"observation":target(true)}});
            let mut output = Vec::new();
            let result = run(
                &mut Cursor::new(format!("{frame}\n")),
                &mut output,
                "fixture",
                "p",
                &[47],
                1000,
            );
            assert_eq!(result.unwrap_err(), DENIED);
            assert_eq!(output.iter().filter(|b| **b == b'\n').count(), 1);
        }
        let (result, phases) = fixture("/x", vec![target(true), json!({"kind":"failed"})]);
        assert_eq!(result.unwrap()["error"], "transport");
        assert_eq!(phases, ["target", "get"]);
    }
}
