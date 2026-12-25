//! Wire shape for the single-use internal Clipboard worker. Parsing does not
//! grant admission, bind a profile, or witness a process.
use serde::{Deserialize, Deserializer};
use std::io;
use zeroize::Zeroize;

pub(crate) const REQUEST_BYTES: usize = 400 * 1024;
const TEXT_BYTES: usize = 64 * 1024;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid installed Clipboard worker frame",
    )
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    ClipboardRead,
    ClipboardWrite,
}

fn optional_field<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: Action,
    #[serde(default, deserialize_with = "optional_field")]
    text: Option<String>,
}
impl Drop for Arguments {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    version: u8,
    pub(super) request_id: String,
    workspace: String,
    pub(super) action: Action,
    arguments: Arguments,
    #[serde(default, deserialize_with = "optional_field")]
    pub(super) timeout_ms: Option<u64>,
}

impl Request {
    pub(super) fn parse(raw: &[u8]) -> io::Result<Self> {
        if raw.len() > REQUEST_BYTES
            || !raw.ends_with(b"\n")
            || raw[..raw.len() - 1].contains(&b'\n')
        {
            return Err(invalid());
        }
        let request: Self = serde_json::from_slice(raw).map_err(|_| invalid())?;
        let id = request.request_id.as_bytes();
        if request.version != 1
            || id.len() != 36
            || !id.iter().enumerate().all(|(i, byte)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
            || request.workspace.trim().is_empty()
            || request.workspace.len() > 1000
            || request.action != request.arguments.action
            || request
                .timeout_ms
                .is_some_and(|ms| !(1..=30_000).contains(&ms))
        {
            return Err(invalid());
        }
        match (request.action, request.arguments.text.as_deref()) {
            (Action::ClipboardRead, None) => {}
            (Action::ClipboardWrite, Some(text))
                if text.chars().count() <= TEXT_BYTES
                    && text.bytes().filter(|byte| *byte != 0).count() <= TEXT_BYTES => {}
            _ => return Err(invalid()),
        }
        Ok(request)
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "phase",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum WorkerFrame {
    Recheck {
        request_id: String,
    },
    Started {
        request_id: String,
    },
    Result {
        request_id: String,
        ok: bool,
        #[serde(default, deserialize_with = "optional_field")]
        result: Option<Success>,
        #[serde(default, deserialize_with = "optional_field")]
        error: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Success {
    ok: bool,
    platform: String,
    #[serde(default, deserialize_with = "optional_field")]
    text: Option<String>,
}
impl Drop for Success {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

pub(super) fn successful_result(result: &Success, action: Action) -> bool {
    result.ok
        && result.platform == "win32"
        && match (action, result.text.as_deref()) {
            (Action::ClipboardRead, Some(text)) => text.len() <= TEXT_BYTES && !text.contains('\0'),
            (Action::ClipboardWrite, None) => true,
            _ => false,
        }
}

pub(super) fn known_error(error: &str, action: Action, started: bool) -> bool {
    match error {
        "CLIPBOARD_WRITE_OUTCOME_UNKNOWN" => action == Action::ClipboardWrite && started,
        "NATIVE_DESKTOP_TURN_UNAVAILABLE"
        | "NATIVE_DESKTOP_TURN_EXPIRED"
        | "CLIPBOARD_UNAVAILABLE"
        | "INVALID_TOOL_ARGUMENTS"
        | "Clipboard text must be a string."
        | "Clipboard text exceeds the 64 KiB safety limit." => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "8ac8c2b3-24a5-4e37-9206-c4eefbe699dd";

    fn wire() -> serde_json::Value {
        json!({"version":1,"requestId":ID,"workspace":"fixture","action":"clipboard_read",
            "arguments":{"action":"clipboard_read"}})
    }
    fn line(value: &serde_json::Value) -> Vec<u8> {
        let mut raw = serde_json::to_vec(value).unwrap();
        raw.push(b'\n');
        raw
    }

    #[test]
    fn dispatch_only_admits_one_exact_clipboard_frame() {
        assert!(Request::parse(&line(&wire())).is_ok());
        let mut invalid = wire();
        for (name, value) in [
            ("path", json!("fixture.exe")),
            ("configPath", json!("fixture.json")),
            ("workId", json!("fixture-work")),
            ("target", json!({})),
            ("timeoutMs", json!(0)),
            ("timeoutMs", json!(30001)),
            ("timeoutMs", json!(null)),
            ("requestId", json!("not-a-uuid")),
        ] {
            invalid[name] = value;
            assert!(Request::parse(&line(&invalid)).is_err(), "{name}");
            invalid = wire();
        }
        assert!(Request::parse(&[line(&wire()), line(&wire())].concat()).is_err());
        invalid["action"] = json!("clipboard_write");
        invalid["arguments"] =
            json!({"action":"clipboard_write","text":"\u{1}".repeat(TEXT_BYTES)});
        let valid_large = line(&invalid);
        assert!(valid_large.len() > 384 * 1024);
        assert!(Request::parse(&valid_large).is_ok());
        invalid["arguments"]["text"] = json!("x".repeat(TEXT_BYTES + 1));
        assert!(Request::parse(&line(&invalid)).is_err());
    }

    #[test]
    fn frames_keep_correlated_id_and_result_kind() {
        assert!(matches!(
            serde_json::from_value::<WorkerFrame>(json!({"phase":"recheck","requestId":ID})),
            Ok(WorkerFrame::Recheck { request_id }) if request_id == ID
        ));
        assert!(matches!(
            serde_json::from_value::<WorkerFrame>(json!({"phase":"started","requestId":ID})),
            Ok(WorkerFrame::Started { request_id }) if request_id == ID
        ));
        assert!(matches!(
            serde_json::from_value::<WorkerFrame>(json!({"phase":"result","requestId":ID,"ok":false,
                "error":"CLIPBOARD_UNAVAILABLE"})),
            Ok(WorkerFrame::Result { request_id, ok:false, result:None, error:Some(error) })
                if request_id == ID && error == "CLIPBOARD_UNAVAILABLE"
        ));
    }

    #[test]
    fn terminal_only_allows_native_clipboard_results_and_fixed_errors() {
        assert!(
            serde_json::from_value::<WorkerFrame>(
                json!({"phase":"result","requestId":ID,"ok":true,
            "result":{"ok":true,"platform":"win32","text":null}})
            )
            .is_err()
        );
        let frame: WorkerFrame =
            serde_json::from_value(json!({"phase":"result","requestId":ID,"ok":true,
            "result":{"ok":true,"platform":"win32","text":"🙂"}}))
            .unwrap();
        let WorkerFrame::Result {
            result: Some(result),
            ..
        } = frame
        else {
            panic!("fixture result");
        };
        assert!(successful_result(&result, Action::ClipboardRead));
        assert!(!successful_result(&result, Action::ClipboardWrite));
        assert!(known_error(
            "CLIPBOARD_WRITE_OUTCOME_UNKNOWN",
            Action::ClipboardWrite,
            true
        ));
        assert!(!known_error(
            "CLIPBOARD_WRITE_OUTCOME_UNKNOWN",
            Action::ClipboardWrite,
            false
        ));
        assert!(!known_error(
            "fixture process arbitrary diagnostic",
            Action::ClipboardRead,
            true
        ));
    }
}

#[cfg(windows)]
pub(crate) fn checked_request(raw: &[u8]) -> io::Result<(String, &'static str)> {
    let request = Request::parse(raw)?;
    let binding = match request.action {
        Action::ClipboardRead => "relai_desktop:clipboard_read",
        Action::ClipboardWrite => "relai_desktop:clipboard_write",
    };
    Ok((request.request_id, binding))
}
