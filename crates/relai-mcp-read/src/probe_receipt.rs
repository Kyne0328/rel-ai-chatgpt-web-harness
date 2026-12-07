//! Wire adapter for already-captured response bytes only. The host owns fetching,
//! origin/route policy, and cancellation. No network target crosses this boundary.
use super::{
    RESPONSE_CAP, VERSION,
    inherited_data::{admitted_stream, read_exact_end},
};
use relai_http_probe_receipt::project_complete_response;
use serde::{Deserialize, Serialize};
use std::io::Read;

// At most six JSON bytes per source byte after lossy UTF-8 and quoting.
// Keep the transport limit below the stock sample limit so even all-control
// titles necessarily fit into the unchanged 128 KiB response cap.
const BODY_CAP: usize = 20 * 1024;
const _: () = assert!(
    BODY_CAP <= relai_http_probe_receipt::MAX_RESPONSE_BYTES && BODY_CAP * 6 + 1024 <= RESPONSE_CAP
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Request {
    pub(super) version: u8,
    mode: Mode,
    body_bytes: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Mode {
    ProbeReceipt,
}

#[derive(Serialize)]
struct Response {
    version: u8,
    mode: Mode,
    receipt: Receipt,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    response_bytes: usize,
    title: String,
}

fn project(input: impl Read, size: usize) -> Option<Vec<u8>> {
    if size > BODY_CAP {
        return None;
    }
    let body = read_exact_end(input, size)?;
    let result = project_complete_response(&body).ok()?;
    let mut json = serde_json::to_vec(&Response {
        version: VERSION,
        mode: Mode::ProbeReceipt,
        receipt: Receipt {
            response_bytes: result.response_bytes,
            title: result.title,
        },
    })
    .ok()?;
    if json.len() >= RESPONSE_CAP {
        return None;
    }
    json.push(b'\n');
    Some(json)
}

pub(super) fn response(control: Request) -> Option<Vec<u8>> {
    let Request {
        mode: Mode::ProbeReceipt,
        body_bytes,
        ..
    } = control;
    project(admitted_stream()?, body_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn value(data: &[u8], body_size: usize) -> Option<Value> {
        serde_json::from_slice(&project(data, body_size)?).ok()
    }

    #[test]
    fn complete_bytes_produce_exact_stock_receipt_including_empty_body() {
        let data = b"<TiTlE>ready &amp; tidy</TITLE>";
        assert_eq!(
            value(data, data.len()),
            Some(json!({
                "version": VERSION,
                "mode":"probeReceipt",
                "receipt":{"responseBytes":data.len(),"title":"ready &amp; tidy"}
            })),
        );
        assert_eq!(
            value(b"", 0),
            Some(
                json!({"version":VERSION,"mode":"probeReceipt","receipt":{"responseBytes":0,"title":""}})
            ),
        );
    }

    #[test]
    fn reject_old_version_authority_fields_and_inexact_frames() {
        use crate::{Request as Control, request};
        assert!(matches!(
            request(
                format!(r#"{{"version":{VERSION},"mode":"probeReceipt","bodyBytes":0}}"#)
                    .as_bytes()
            ),
            Some(Control::ProbeReceipt(_))
        ));
        for frame in [
            format!(
                r#"{{"version":{},"mode":"probeReceipt","bodyBytes":0}}"#,
                VERSION - 1
            )
            .as_bytes(),
            format!(
                r#"{{"version":{VERSION},"mode":"probeReceipt","bodyBytes":0,"url":"ignored"}}"#
            )
            .as_bytes(),
            format!(r#"{{"version":{VERSION},"mode":"probeReceipt","bodyBytes":0,"bodyBytes":0}}"#)
                .as_bytes(),
            format!(r#"{{"version":{VERSION},"mode":"probeReceipt","bodyBytes":-1}}"#).as_bytes(),
        ] {
            assert!(request(frame).is_none());
        }
        let mut padded =
            format!(r#"{{"version":{VERSION},"mode":"probeReceipt","bodyBytes":0}}"#).into_bytes();
        padded.resize(crate::REQUEST_CAP, b' ');
        assert!(request(padded.as_slice()).is_some());
        padded.push(b' ');
        assert!(request(padded.as_slice()).is_none());
        for (bytes, declared) in [
            (b"X".as_slice(), 0),
            (b"XY".as_slice(), 1),
            (b"".as_slice(), 1),
            (b"".as_slice(), BODY_CAP + 1),
        ] {
            assert!(value(bytes, declared).is_none());
        }
    }

    #[test]
    fn even_largest_fully_escaped_selected_title_fits_same_cap() {
        let mut body = b"<title>".to_vec();
        let n = BODY_CAP - b"<title></title>".len();
        body.resize(body.len() + n, b'\x00');
        body.extend_from_slice(b"</title>");
        let result = project(body.as_slice(), BODY_CAP).unwrap();
        assert!(result.len() >= n * 6 && result.len() <= RESPONSE_CAP);
        assert_eq!(
            value(&body, BODY_CAP).unwrap()["receipt"]["title"]
                .as_str()
                .unwrap()
                .len(),
            n
        );
    }
}
