//! One request/reply on a *dedicated inherited owner-worker channel*.
//! Native host input is exactly the requested month; it never includes paths,
//! SQL, IDs, a caller token, account data, cancellation or mutations.
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    num::NonZeroU64,
};

pub(super) const WORLD: &std::ffi::CStr = c"RelAiNativeAnalyticsRead";
pub(super) const NAME: &std::ffi::CStr = c"relaiAnalyticsReadMonth";
const REQUEST: &[u8; 4] = b"RAL1";
const REPLY: &[u8; 4] = b"RAL2";
pub(super) const MAX: usize = 768 * 1024;
const SAFE: u64 = 9_007_199_254_740_991;
const TOTALS: &[&str] = &[
    "toolCalls",
    "successes",
    "failures",
    "reliabilityCalls",
    "reliableCalls",
    "infrastructureFailures",
    "operationFailures",
    "recoverableFailures",
    "cancellations",
    "executionMs",
];
const TRANSPORT: &[&str] = &[
    "request_started",
    "request_reached_runtime",
    "request_cancelled",
    "request_interrupted",
    "connection_closed",
    "upstream_5xx",
    "response_delivered",
];
const INTENTS: &[&str] = &[
    "auto",
    "investigation",
    "bugfix",
    "feature",
    "refactor",
    "migration",
    "cleanup",
    "documentation",
    "performance",
    "review",
    "release",
    "other",
    "untracked",
];
const USE_CASES: &[&str] = &[
    "explore",
    "edit",
    "execute",
    "validate",
    "browser",
    "desktop",
    "review_recover",
    "publish",
    "work_session",
    "other",
];
const REASONS: &[&str] = &[
    "cancelled",
    "timeout",
    "authorization",
    "capacity",
    "transport",
    "policy",
    "workspace",
    "git",
    "process",
    "validation",
    "task",
    "stale",
    "search",
    "desktop",
    "app",
    "internal",
    "unclassified",
];
const TOOLS: &[&str] = &[
    "relai_compose",
    "relai_work",
    "relai_snapshot",
    "relai_read",
    "relai_search",
    "relai_inspect",
    "relai_edit",
    "relai_exec",
    "relai_process",
    "relai_ui",
    "relai_browser",
    "relai_desktop",
    "relai_computer",
    "relai_validate",
    "relai_changes",
    "relai_publish",
    "unknown-tool",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Month([u8; 7]);
fn two(x: &[u8]) -> u32 {
    u32::from(x[0] - b'0') * 10 + u32::from(x[1] - b'0')
}
impl Month {
    pub(super) fn new(b: &[u8]) -> Option<Self> {
        let b: [u8; 7] = b.try_into().ok()?;
        (b[4] == b'-'
            && b[..4].iter().chain(&b[5..]).all(u8::is_ascii_digit)
            && &b[..4] != b"0000"
            && (1..=12).contains(&two(&b[5..])))
        .then_some(Self(b))
    }
    pub(super) fn text(&self) -> &str {
        std::str::from_utf8(&self.0).expect("admitted ASCII month")
    }
    fn days(self) -> u32 {
        let y = two(&self.0[..2]) * 100 + two(&self.0[2..4]);
        match two(&self.0[5..]) {
            2 if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
    fn hour(self, s: &str) -> bool {
        let s = s.as_bytes();
        s.len() == 13
            && s.starts_with(&self.0)
            && s[7] == b'-'
            && s[10] == b'T'
            && s[8..10].iter().chain(&s[11..]).all(u8::is_ascii_digit)
            && (1..=self.days()).contains(&two(&s[8..10]))
            && two(&s[11..]) < 24
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub(crate) id: NonZeroU64,
    pub(crate) month: Month,
}
fn malformed() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
impl Request {
    pub(super) fn write(self, mut w: impl Write) -> io::Result<()> {
        let mut frame = [0u8; 19];
        frame[..4].copy_from_slice(REQUEST);
        frame[4..12].copy_from_slice(&self.id.get().to_be_bytes());
        frame[12..].copy_from_slice(&self.month.0);
        w.write_all(&frame)
    }
    pub(super) fn read(mut r: impl Read) -> io::Result<Self> {
        let mut b = [0; 19];
        r.read_exact(&mut b)?;
        if &b[..4] != REQUEST || r.read(&mut [0u8; 1])? != 0 {
            return Err(malformed());
        }
        let id = NonZeroU64::new(u64::from_be_bytes(b[4..12].try_into().unwrap()))
            .ok_or_else(malformed)?;
        let month = Month::new(&b[12..]).ok_or_else(malformed)?;
        Ok(Self { id, month })
    }
}
pub(super) fn respond(
    mut w: impl Write,
    req: Request,
    projection: Option<Value>,
) -> io::Result<()> {
    let bytes = projection
        .filter(|p| shape(req.month, p))
        .and_then(|p| serde_json::to_vec(&p).ok())
        .filter(|b| b.len() <= MAX);
    let mut frame = [0u8; 24];
    frame[..4].copy_from_slice(REPLY);
    frame[4..12].copy_from_slice(&req.id.get().to_be_bytes());
    frame[12..19].copy_from_slice(&req.month.0);
    if let Some(bytes) = bytes {
        frame[19] = 1;
        frame[20..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        w.write_all(&frame)?;
        w.write_all(&bytes)
    } else {
        w.write_all(&frame)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Projection(String);
impl Projection {
    pub(super) fn as_text(&self) -> &str {
        &self.0
    }
}
pub(super) fn response(mut r: impl Read, expect: Request) -> io::Result<Option<Projection>> {
    let mut h = [0u8; 24];
    r.read_exact(&mut h)?;
    if &h[..4] != REPLY || h[4..12] != expect.id.get().to_be_bytes() || h[12..19] != expect.month.0
    {
        return Err(malformed());
    }
    let size = u32::from_be_bytes(h[20..].try_into().unwrap()) as usize;
    if h[19] == 0 && size == 0 && r.read(&mut [0; 1])? == 0 {
        return Ok(None);
    }
    if h[19] != 1 || size == 0 || size > MAX {
        return Err(malformed());
    }
    let mut b = vec![0u8; size];
    r.read_exact(&mut b)?;
    if r.read(&mut [0; 1])? != 0 {
        return Err(malformed());
    }
    let p: Value = serde_json::from_slice(&b).map_err(|_| malformed())?;
    // A second gate after the worker. Canonical serialization makes duplicate
    // object keys and noncanonical alternate encodings impossible on the wire.
    if !shape(expect.month, &p) || serde_json::to_vec(&p).ok().as_ref() != Some(&b) {
        return Err(malformed());
    }
    String::from_utf8(b)
        .map(Projection)
        .map(Some)
        .map_err(|_| malformed())
}
const FIELDS: &[&str] = &[
    "month",
    "totals",
    "transport",
    "series",
    "transportSeries",
    "taskIntents",
    "taskIntentSeries",
    "activityMatrix",
    "activityMatrixSeries",
    "failureCategories",
    "failureCategorySeries",
    "tools",
    "toolSeries",
];
fn count(x: &Value) -> bool {
    x.as_u64().is_some_and(|v| v <= SAFE)
}
fn exact(
    row: &Value,
    counts: &[&str],
    extra: &[&str],
    labels: &[(&str, &[&str])],
    hour: Option<Month>,
) -> bool {
    let Some(row) = row.as_object() else {
        return false;
    };
    row.len() == counts.len() + extra.len() + labels.len() + usize::from(hour.is_some())
        && counts
            .iter()
            .chain(extra)
            .all(|k| row.get(*k).is_some_and(count))
        && labels.iter().all(|(k, allowed)| {
            row.get(*k)
                .and_then(Value::as_str)
                .is_some_and(|v| allowed.contains(&v))
        })
        && hour.is_none_or(|m| {
            row.get("hour")
                .and_then(Value::as_str)
                .is_some_and(|s| m.hour(s))
        })
}
struct Rows<'a> {
    key: &'a str,
    limit: usize,
    counts: &'a [&'a str],
    extra: &'a [&'a str],
    labels: &'a [(&'a str, &'a [&'a str])],
    hourly: bool,
}
pub(super) fn shape(m: Month, p: &Value) -> bool {
    if !p
        .as_object()
        .is_some_and(|x| x.len() == FIELDS.len() && FIELDS.iter().all(|k| x.contains_key(*k)))
        || p["month"] != m.text()
        || !exact(&p["totals"], TOTALS, &["requests", "activeDays"], &[], None)
        || !exact(&p["transport"], TRANSPORT, &[], &[], None)
    {
        return false;
    }
    let rows = [
        Rows {
            key: "series",
            limit: 744,
            counts: TOTALS,
            extra: &["requests"],
            labels: &[],
            hourly: true,
        },
        Rows {
            key: "transportSeries",
            limit: 744,
            counts: TRANSPORT,
            extra: &[],
            labels: &[],
            hourly: true,
        },
        Rows {
            key: "taskIntents",
            limit: 13,
            counts: &["tasks"],
            extra: &[],
            labels: &[("intent", INTENTS)],
            hourly: false,
        },
        Rows {
            key: "taskIntentSeries",
            limit: 13 * 744,
            counts: &["tasks"],
            extra: &[],
            labels: &[("intent", INTENTS)],
            hourly: true,
        },
        Rows {
            key: "activityMatrix",
            limit: 130,
            counts: TOTALS,
            extra: &[],
            labels: &[("intent", INTENTS), ("useCase", USE_CASES)],
            hourly: false,
        },
        Rows {
            key: "activityMatrixSeries",
            limit: 16384,
            counts: TOTALS,
            extra: &[],
            labels: &[("intent", INTENTS), ("useCase", USE_CASES)],
            hourly: true,
        },
        Rows {
            key: "failureCategories",
            limit: 17,
            counts: &["failures"],
            extra: &[],
            labels: &[("category", REASONS)],
            hourly: false,
        },
        Rows {
            key: "failureCategorySeries",
            limit: 17 * 744,
            counts: &["failures"],
            extra: &[],
            labels: &[("category", REASONS)],
            hourly: true,
        },
        Rows {
            key: "tools",
            limit: 17,
            counts: TOTALS,
            extra: &[],
            labels: &[("tool", TOOLS)],
            hourly: false,
        },
        Rows {
            key: "toolSeries",
            limit: 17 * 744,
            counts: TOTALS,
            extra: &[],
            labels: &[("tool", TOOLS)],
            hourly: true,
        },
    ];
    rows.into_iter().all(|r| {
        p[r.key].as_array().is_some_and(|items| {
            items.len() <= r.limit
                && items
                    .iter()
                    .all(|v| exact(v, r.counts, r.extra, r.labels, r.hourly.then_some(m)))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rq() -> Request {
        Request {
            month: Month::new(b"2026-11").unwrap(),
            id: NonZeroU64::new(10).unwrap(),
        }
    }
    #[test]
    fn only_fixed_month_and_complete_private_frame() {
        for b in [
            "2026-1",
            " 2026-11",
            "2026-00",
            "2026-13",
            "0000-11",
            "2026-11\0",
            "../../../",
            "https://example.com",
            "{\"month\":\"2026-11\"}",
        ] {
            assert!(Month::new(b.as_bytes()).is_none());
        }
        assert!(!Month::new(b"1900-02").unwrap().hour("1900-02-29T12"));
        assert!(Month::new(b"2000-02").unwrap().hour("2000-02-29T12"));
        let q = rq();
        let mut b = Vec::new();
        q.write(&mut b).unwrap();
        assert_eq!(Request::read(&*b).unwrap(), q);
        assert!(Request::read(&b[..18]).is_err());
        b.push(0);
        assert!(Request::read(&*b).is_err());
        b.pop();
        b[2] = b'S';
        assert!(Request::read(&*b).is_err());
    }
    #[test]
    fn service_reply_rejects_wrong_id_size_route_month_text_and_extra_keys() {
        let q = rq();
        let mut visible: Value = serde_json::from_str(include_str!(
            "../../analytics-breakdown-snapshot-dec04/receipts/rust-dirty-month.json"
        ))
        .unwrap();
        assert!(shape(q.month, &visible));
        let mut raw = vec![];
        respond(&mut raw, q, Some(visible.clone())).unwrap();
        assert!(
            response(&*raw, q)
                .unwrap()
                .unwrap()
                .as_text()
                .contains("relai_read")
        );
        for i in [0, 11, 18, 19, 20] {
            let mut b = raw.clone();
            b[i] ^= 1;
            assert!(response(&*b, q).is_err());
        }
        assert!(response(&raw[..raw.len() - 1], q).is_err());
        raw.push(0);
        assert!(response(&*raw, q).is_err());
        visible["tools"][0]["tool"] = "../../../PRIVATE".into();
        let mut denied = vec![];
        respond(&mut denied, q, Some(visible)).unwrap();
        assert_eq!(response(&*denied, q).unwrap(), None);
        let q2 = Request {
            id: NonZeroU64::new(11).unwrap(),
            month: q.month,
        };
        assert!(response(&*denied, q2).is_err());
    }
}
