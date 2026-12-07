//! Compact an already-authorized Work projection. The parent owns record lookup
//! and continuity; the helper only reads an exact DTO from its inherited stream.
use super::{
    RESPONSE_CAP, VERSION,
    inherited_data::{admitted_stream, read_exact_end},
};
use relai_work_summary::{MAX_INPUT_BYTES, Summary, compact_session_json};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{fmt, io::Read};

const MODE: &str = "workSummary";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Request {
    pub(super) version: u8,
    #[serde(rename = "mode", deserialize_with = "work_mode")]
    _mode: (),
    body_bytes: usize,
}

fn work_mode<'de, D: Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    (String::deserialize(d)? == MODE)
        .then_some(())
        .ok_or_else(|| de::Error::custom("expected workSummary"))
}

// Derived structs also accept tuples. This private control requires named keys
// and preserves serde's duplicate-field and unknown-field rejections.
pub(super) fn from_map<'de, D: Deserializer<'de>>(d: D) -> Result<Request, D::Error> {
    struct Named;
    impl<'de> Visitor<'de> for Named {
        type Value = Request;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a Work summary control object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Request, A::Error> {
            Request::deserialize(MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Named)
}

#[derive(Serialize)]
struct Response {
    version: u8,
    mode: &'static str,
    receipt: Summary,
}

fn project(input: impl Read, size: usize) -> Option<Vec<u8>> {
    if !(1..=MAX_INPUT_BYTES).contains(&size) {
        return None;
    }
    let body = read_exact_end(input, size)?;
    let mut bytes = serde_json::to_vec(&Response {
        version: VERSION,
        mode: MODE,
        receipt: compact_session_json(&body)?,
    })
    .ok()?;
    if bytes.len() >= RESPONSE_CAP {
        return None;
    }
    bytes.push(b'\n');
    Some(bytes)
}

pub(super) fn response(control: Request) -> Option<Vec<u8>> {
    project(admitted_stream()?, control.body_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Request as Control, request};
    use serde_json::{Value, json};

    #[test]
    fn exact_named_control_only() {
        let wire = |v, n| format!(r#"{{"version":{v},"mode":"workSummary","bodyBytes":{n}}}"#);
        assert!(matches!(
            request(wire(VERSION, 2).as_bytes()),
            Some(Control::WorkSummary(_))
        ));
        for invalid in [
            wire(VERSION - 1, 2),
            wire(VERSION, -1),
            format!(r#"[{VERSION},"workSummary",2]"#),
            format!(r#"{{"version":{VERSION},"mode":{{"workSummary":null}},"bodyBytes":2}}"#),
            format!(r#"{{"version":{VERSION},"mode":"workSummary"}}"#),
            format!(r#"{{"version":{VERSION},"mode":"workSummary","bodyBytes":2,"command":"no"}}"#),
            format!(r#"{{"version":{VERSION},"mode":"workSummary","bodyBytes":2,"bodyBytes":2}}"#),
        ] {
            assert!(request(invalid.as_bytes()).is_none(), "{invalid}");
        }
    }

    #[test]
    fn exact_complete_dto_emits_lf_terminated_compact_receipt() {
        let body =
            br#"{"objective":"  Ship ","changedFiles":["one","one"],"currentStage":"verify"}"#;
        let result = project(body.as_slice(), body.len()).unwrap();
        assert_eq!(result.last(), Some(&b'\n'));
        assert!(result.len() <= RESPONSE_CAP);
        assert_eq!(
            serde_json::from_slice::<Value>(&result).unwrap(),
            json!({"version":VERSION, "mode":"workSummary", "receipt":{
                "goal":"Ship", "changes":["one"], "current":{"stage":"verify"}
            }})
        );
        let mut largest = b"{}".to_vec();
        largest.resize(MAX_INPUT_BYTES, b' ');
        assert!(project(largest.as_slice(), largest.len()).is_some());
    }

    #[test]
    fn inexact_overlong_or_out_of_contract_body_emits_nothing() {
        for (body, len) in [
            (b"{}".as_slice(), 0),
            (b"{}", 1),
            (b"{}", 3),
            (b"{}", MAX_INPUT_BYTES + 1),
            (b"{}!", 2),
        ] {
            assert!(project(body, len).is_none());
        }
        for body in [
            b"[]".as_slice(),
            br#"{"continuity":{}}"#,
            br#"{"status":"x","status":"y"}"#,
            br#"{"events":[[]]}"#,
            br#"{"result":{"raw":true}}"#,
            b"{\xff}",
        ] {
            assert!(project(body, body.len()).is_none());
        }
    }
}
