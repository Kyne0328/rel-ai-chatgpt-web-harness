//! Browser-fallback JSON export of the *already authorized*, normalized ordinary
//! Diagnostics response. No request body, filename, path, clock or I/O source.
//! The caller owns authentication, alias selection and report construction; this
//! structural check is neither an authorization layer nor a sanitizer for raw logs.
use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::Value;
use std::io::{self, Write};

const MAX_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn export(report: &Value, exported_at: &str) -> Option<(String, Vec<u8>)> {
    if !utc_ms(exported_at) || !ordinary_report(report) {
        return None;
    }
    let mut out = Limited(Vec::new());
    serde_json::to_writer_pretty(
        &mut out,
        &Envelope {
            exported_at,
            report,
        },
    )
    .ok()?;
    // The validated fixed-width ASCII clock is the only variable filename input.
    let name = format!(
        "relai-diagnostic-state-{}{}{}-{}{}{}Z.json",
        &exported_at[..4],
        &exported_at[5..7],
        &exported_at[8..10],
        &exported_at[11..13],
        &exported_at[14..16],
        &exported_at[17..19]
    );
    Some((name, out.0))
}

struct Envelope<'a> {
    exported_at: &'a str,
    report: &'a Value,
}

impl Serialize for Envelope<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // A json! object would reorder the release's three envelope properties.
        let mut object = serializer.serialize_struct("DiagnosticState", 3)?;
        object.serialize_field("schemaVersion", &1u8)?;
        object.serialize_field("exportedAt", self.exported_at)?;
        object.serialize_field("report", self.report)?;
        object.end()
    }
}

struct Limited(Vec<u8>);
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(io::Error::other("diagnostic export limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn utc_ms(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 24
        || !b.iter().enumerate().all(|(i, &v)| match i {
            4 | 7 => v == b'-',
            10 => v == b'T',
            13 | 16 => v == b':',
            19 => v == b'.',
            23 => v == b'Z',
            _ => v.is_ascii_digit(),
        })
    {
        return false;
    }
    let n = |start: usize, end: usize| {
        b[start..end]
            .iter()
            .fold(0u32, |acc, x| acc * 10 + u32::from(*x - b'0'))
    };
    let year = n(0, 4);
    let days = match n(5, 7) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&n(8, 10)) && n(11, 13) < 24 && n(14, 16) < 60 && n(17, 19) < 60
}

fn exact(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.len() == keys.len() && keys.iter().all(|k| m.contains_key(*k)))
}
fn empty(v: &Value) -> bool {
    v.as_array().is_some_and(Vec::is_empty)
}
fn lane(v: &Value) -> bool {
    let lane = &v["host"]["lanes"]["repositoryQuery"];
    v.is_null()
        || (exact(v, &["host"])
            && exact(&v["host"], &["lanes"])
            && exact(&v["host"]["lanes"], &["repositoryQuery"])
            && exact(lane, &["active", "limit", "queued"])
            && lane["limit"] == 1
            && lane["queued"] == 0
            && matches!(lane["active"].as_u64(), Some(0 | 1)))
}
fn finding(v: &Value) -> bool {
    let d = &v["details"];
    let a = &v["action"];
    exact(
        v,
        &[
            "action",
            "code",
            "context",
            "details",
            "id",
            "impact",
            "recommendation",
            "severity",
            "title",
        ],
    ) && [
        "code",
        "id",
        "impact",
        "recommendation",
        "severity",
        "title",
    ]
    .iter()
    .all(|k| v[*k].is_string())
        && empty(&v["context"])
        && exact(a, &["href", "label"])
        && a["href"].is_string()
        && a["label"].is_string()
        && d.as_object().is_some_and(|m| {
            m.iter().all(|(k, v)| match k.as_str() {
                "endpointStatus" | "severity" | "code" | "workspace" | "message" => v.is_string(),
                "scopeLimited" | "staticBearerConfigured" => v.is_boolean(),
                "excludedWorkspaceCount" => v.is_u64(),
                "mutationBlock" => {
                    exact(
                        v,
                        &[
                            "blocked",
                            "code",
                            "blockedAt",
                            "terminationCertainty",
                            "recoveryRequired",
                            "source",
                            "message",
                        ],
                    ) && v["blocked"].is_boolean()
                        && v["blockedAt"].is_null()
                        && v["recoveryRequired"].is_boolean()
                        && ["code", "terminationCertainty", "source", "message"]
                            .iter()
                            .all(|k| v[*k].is_string())
                }
                _ => false,
            })
        })
}

fn ordinary_report(r: &Value) -> bool {
    let keys = [
        "ok",
        "generatedAt",
        "scope",
        "application",
        "summary",
        "findings",
        "connectionState",
        "checks",
        "tunnelHealth",
        "resourceDiagnostics",
        "logs",
        "reportText",
    ];
    let (scope, app, summary, conn, logs) = (
        &r["scope"],
        &r["application"],
        &r["summary"],
        &r["connectionState"],
        &r["logs"],
    );
    let (rt, persist) = (&logs["runtime"], &logs["runtime"]["persistence"]);
    let Some(rows) = r["findings"].as_array() else {
        return false;
    };
    exact(r, &keys)
        && r["ok"] == true
        && r["generatedAt"].as_str().is_some_and(utc_ms)
        && exact(scope, &["workspace"])
        && scope["workspace"].as_str().is_some_and(|s| {
            s.len() <= 80
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        && exact(app, &["version", "build"])
        && app["version"].is_string()
        && app["build"].is_string()
        && exact(
            summary,
            &["blocking", "warnings", "recommendations", "total"],
        )
        && ["blocking", "warnings", "recommendations"]
            .iter()
            .all(|k| summary[*k].is_u64())
        && summary["total"].as_u64() == Some(rows.len() as u64)
        && rows.len() <= 131
        && rows.iter().all(finding)
        && exact(conn, &["localService", "publicEndpoint"])
        && ["localService", "publicEndpoint"]
            .iter()
            .all(|k| exact(&conn[*k], &["status"]) && conn[*k]["status"].is_string())
        && r["checks"].as_array().is_some_and(|items| {
            (2..=3).contains(&items.len())
                && items.iter().all(|item| {
                    exact(item, &["id", "title", "status", "detail"])
                        && item
                            .as_object()
                            .is_some_and(|o| o.values().all(Value::is_string))
                })
        })
        && r["tunnelHealth"].is_null()
        && lane(&r["resourceDiagnostics"])
        && exact(logs, &["failedActivity", "requests", "runtime"])
        && empty(&logs["failedActivity"])
        && empty(&logs["requests"])
        && exact(
            rt,
            &[
                "available",
                "persistent",
                "persistence",
                "revision",
                "count",
                "entries",
            ],
        )
        && rt["available"] == false
        && rt["persistent"] == false
        && rt["revision"] == 0
        && rt["count"] == 0
        && empty(&rt["entries"])
        && exact(
            persist,
            &["healthy", "failureCount", "lastFailureAt", "lastError"],
        )
        && persist["healthy"] == true
        && persist["failureCount"] == 0
        && persist["lastFailureAt"].is_null()
        && persist["lastError"] == ""
        && r["reportText"].as_str().is_some_and(|s| !s.is_empty())
}
