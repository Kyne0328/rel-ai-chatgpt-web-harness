//! Private inherited-descriptor helper for ordinary reads, saved-review replay,
//! response receipts, process-list projections, and compact Work summaries.
//! It never resolves a display label into authority or connects to a service.
//! Directory collection can inspect only descendants of the admitted directory.

mod artifact_protocol;
mod batch_protocol;
mod directory_protocol;
mod inherited_data;
mod probe_receipt;
mod process_list;
mod replay;
mod spill_protocol;
mod work_summary;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("relai-mcp-read is only built for Linux x86-64");

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{
    collections::BTreeMap,
    fmt,
    fs::File,
    io::{self, Read, Write},
    marker::PhantomData,
    os::{fd::FromRawFd, unix::fs::MetadataExt},
    process::ExitCode,
};

const FD: i32 = 3;
const VERSION: u8 = 6;
const REQUEST_CAP: usize = 256;
// Only explicitly labelled descriptor actions use the larger control budget.
const LABELLED_REQUEST_CAP: usize = 8192;
const RESPONSE_CAP: usize = 128 * 1024;
const MAX_RETURNED: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Ordinary(#[serde(deserialize_with = "named")] OrdinaryAction),
    Batch(#[serde(deserialize_with = "named")] batch_protocol::Control),
    Directory(#[serde(deserialize_with = "named")] directory_protocol::Control),
    Retained(#[serde(deserialize_with = "named")] spill_protocol::Control),
    Artifact(#[serde(deserialize_with = "named")] artifact_protocol::Control),
    Replay(replay::Request),
    ProbeReceipt(probe_receipt::Request),
    ProcessList(process_list::Request),
    WorkSummary(#[serde(deserialize_with = "work_summary::from_map")] work_summary::Request),
}

// Named wire objects only. Keep serde's duplicate/unknown-field rejection and
// do not accept the tuple representation that derived structs also deserialize.
fn named<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    struct Named<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
        type Value = T;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a named control object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Named(PhantomData))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrdinaryAction {
    version: u8,
    mode: String,
    // The parent associates these display names with the read-only FD before
    // dispatch. They are never converted to native paths or used to open files.
    workspace: String,
    label: String,
    #[serde(deserialize_with = "named")]
    arguments: Arguments,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Arguments {
    workspace: String,
    paths: [String; 1],
    max_bytes: usize,
    guidance_mode: String,
    #[serde(
        default,
        deserialize_with = "endpoint",
        skip_serializing_if = "Option::is_none"
    )]
    start_line: Option<u64>,
    #[serde(
        default,
        deserialize_with = "endpoint",
        skip_serializing_if = "Option::is_none"
    )]
    end_line: Option<u64>,
}

fn endpoint<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    // Absent is meaningful; explicit null is not a private protocol endpoint.
    u64::deserialize(d).map(Some)
}

fn display_workspace(alias: &str) -> bool {
    !alias.is_empty() && alias.len() <= 1000 && !alias.contains(['/', '\\', ':'])
        && !matches!(alias, "." | "..") && !alias.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

// A relative display label, never permission to open the named path.
fn ordinary_label(label: &str) -> bool {
    label.len() <= 512
        && label.split('/').count() <= 8
        && label.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 128
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
        && relai_read_action::ordinary_navigation_label(label)
}

// Single and batch modes must admit exactly the same bounded labelled selections.
fn ordinary_limit(
    label: &str,
    start: Option<u64>,
    end: Option<u64>,
    guidance: &str,
    max: usize,
) -> Option<usize> {
    if !ordinary_label(label) || !(1000..=MAX_RETURNED).contains(&max) {
        return None;
    }
    match (start, end, guidance) {
        (None, None, "none" | "compact" | "full") => Some(max),
        (Some(s), Some(e), "none") if s > 0 && e >= s && e <= 10_000_000 && e - s < 256 => {
            Some(relai_read_action::MAX_TEXT_PER_CALL)
        }
        _ => None,
    }
}

impl OrdinaryAction {
    fn physical_limit(&self) -> Option<usize> {
        let a = &self.arguments;
        if self.mode != "ordinaryAction"
            || self.workspace != a.workspace
            || !display_workspace(&self.workspace)
            || self.label != a.paths[0]
        {
            return None;
        }
        ordinary_limit(
            &self.label,
            a.start_line,
            a.end_line,
            &a.guidance_mode,
            a.max_bytes,
        )
    }
}

fn request(input: impl Read) -> Option<Request> {
    let mut bytes = Vec::new();
    input
        .take((LABELLED_REQUEST_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > LABELLED_REQUEST_CAP {
        return None;
    }
    let request: Request = serde_json::from_slice(&bytes).ok()?;
    let version = match &request {
        Request::Ordinary(control) => {
            control.physical_limit()?;
            control.version
        }
        Request::Batch(control) => control.version_if_well_formed()?,
        Request::Directory(control) => control.version_if_well_formed()?,
        Request::Retained(control) => control.version_if_well_formed()?,
        _ if bytes.len() > REQUEST_CAP => return None,
        Request::Artifact(control) => control.version_if_well_formed()?,
        Request::Replay(replay) => replay.version,
        Request::ProbeReceipt(probe_receipt) => probe_receipt.version,
        Request::ProcessList(process_list) => process_list.version,
        Request::WorkSummary(control) => control.version,
    };
    (version == VERSION).then_some(request)
}

fn admitted_input() -> Option<File> {
    inherited_readonly(FD)
}

fn inherited_readonly(fd: i32) -> Option<File> {
    // SAFETY: F_GETFL only observes the designated inherited descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_PATH != 0 {
        return None;
    }
    // SAFETY: F_GETFL proved this inherited slot is open. This single-threaded
    // process adopts each selected slot once, before using it for the action.
    Some(unsafe { File::from_raw_fd(fd) })
}

fn ordinary_response(control: OrdinaryAction, file: &File) -> Option<Vec<u8>> {
    let physical_limit = control.physical_limit()?;
    let observed = file.metadata().ok()?;
    if !observed.is_file() || observed.nlink() != 1 || observed.len() > physical_limit as u64 {
        return None;
    }
    let args = serde_json::to_value(control.arguments).ok()?;
    let files = BTreeMap::from([(control.label, file)]);
    let result = relai_read_action::call_descriptor_files(
        &control.workspace,
        args.as_object()?,
        &files,
        false,
        physical_limit,
    )
    .ok()?;
    ordinary_frame(result, RESPONSE_CAP)
}

fn ordinary_frame(result: serde_json::Value, cap: usize) -> Option<Vec<u8>> {
    #[derive(Serialize)]
    struct Reply {
        version: u8,
        result: serde_json::Value,
    }
    let mut bytes = serde_json::to_vec(&Reply {
        version: VERSION,
        result,
    })
    .ok()?;
    if bytes.len() >= cap {
        return None;
    }
    bytes.push(b'\n');
    Some(bytes)
}

fn response() -> Option<Vec<u8>> {
    if std::env::args_os().nth(1).is_some() {
        return None;
    }
    match request(io::stdin().lock())? {
        Request::Ordinary(control) => ordinary_response(control, &admitted_input()?),
        Request::Batch(control) => control.response(),
        Request::Directory(control) => control.response(&admitted_input()?),
        Request::Retained(control) => control.response(&admitted_input()?),
        Request::Artifact(control) => control.response(&admitted_input()?),
        Request::Replay(control) => replay::response(control),
        Request::ProbeReceipt(control) => probe_receipt::response(control),
        Request::ProcessList(control) => process_list::response(control),
        Request::WorkSummary(control) => work_summary::response(control),
    }
}

fn main() -> ExitCode {
    match response() {
        Some(bytes) if io::stdout().lock().write_all(&bytes).is_ok() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn frame() -> Value {
        json!({"version":VERSION, "mode":"ordinaryAction", "workspace":"project", "label":"src/note.txt",
            "arguments":{"workspace":"project","paths":["src/note.txt"],"maxBytes":1000,"guidanceMode":"full"}})
    }

    #[test]
    fn only_exact_bounded_whole_or_window_is_admitted() {
        let get = |v: Value| match request(v.to_string().as_bytes()) {
            Some(Request::Ordinary(c)) => c.physical_limit(),
            _ => None,
        };
        assert_eq!(get(frame()), Some(1000));
        let mut window = frame();
        window["arguments"]["guidanceMode"] = json!("none");
        window["arguments"]["startLine"] = json!(1);
        window["arguments"]["endLine"] = json!(256);
        assert_eq!(get(window.clone()), Some(96 * 1024));
        for (field, val) in [
            ("workspace", json!("other")),
            ("startLine", Value::Null),
            ("endLine", json!(257)),
            ("guidanceMode", json!("compact")),
            ("maxBytes", json!(16385)),
            ("paths", json!(["src"])),
            ("paths", json!(["src/note.txt", "other.txt"])),
            ("ranges", json!([])),
            ("connector", json!(true)),
            ("asResource", json!(true)),
        ] {
            let mut invalid = window.clone();
            invalid["arguments"][field] = val;
            assert_eq!(get(invalid), None, "{field}");
        }
        for label in [
            "/tmp/note",
            "a/../b",
            "key.pem",
            "secrets/note.txt",
            ".git/config",
        ] {
            let mut invalid = frame();
            invalid["label"] = json!(label);
            invalid["arguments"]["paths"] = json!([label]);
            assert_eq!(get(invalid), None);
        }
    }

    #[test]
    fn explicit_version_forms_and_narrow_legacy_frame_cap() {
        let good = frame().to_string();
        for wire in [
            good.replacen("\"ordinaryAction\"", "\"whole\"", 1),
            good.replacen("\"version\":6", "\"version\":7", 1),
            good.replacen(
                "\"maxBytes\":1000",
                "\"maxBytes\":1000,\"maxBytes\":3000",
                1,
            ),
            format!("{}{}", good, " ".repeat(LABELLED_REQUEST_CAP)),
            r#"{"version":6,"mode":"whole","maxBytes":1000}"#.into(),
            r#"{"version":6,"startLine":1,"endLine":2,"maxBytes":1000}"#.into(),
            format!(
                r#"{{"version":6,"mode":"workSummary","bodyBytes":2}}{}"#,
                " ".repeat(REQUEST_CAP)
            ),
        ] {
            assert!(request(wire.as_bytes()).is_none());
        }
        let label = format!("{}/{}", "x".repeat(120), "y".repeat(120));
        let mut long = frame();
        long["label"] = json!(label);
        long["arguments"]["paths"] = json!([label]);
        let bytes = long.to_string();
        assert!(bytes.len() > REQUEST_CAP);
        assert!(matches!(
            request(bytes.as_bytes()),
            Some(Request::Ordinary(_))
        ));
    }
}
