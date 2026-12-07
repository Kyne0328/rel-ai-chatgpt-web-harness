//! Projection of the host's immutable, already-admitted observation.
//! Opaque labels establish internal consistency, not identity or authorization.
use super::{
    RESPONSE_CAP, VERSION,
    inherited_data::{admitted_stream, read_exact_end},
};
use relai_process_records::{
    Phase, Projection, Record, Row, Scope, Selection, Snapshot, project_process_list,
};
use serde::{Deserialize, Serialize};
use std::io::Read;

const BODY_CAP: usize = 120 * 1024;
const MAX_ROWS: usize = 4096;
const MAX_SAFE_MS: u64 = (1 << 53) - 1;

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
    ProcessList,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Body {
    admitted_scope: WireScope,
    now_ms: u64,
    selection: WireSelection,
    observation: Observation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireScope {
    owner_key: String,
    workspace_key: String,
}

#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
enum Observation {
    Unavailable,
    Observed {
        scope: WireScope,
        observed_ms: u64,
        expires_ms: u64,
        rows: Vec<WireRow>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireSelection {
    #[serde(deserialize_with = "Option::deserialize")]
    phase: Option<WirePhase>,
    include_terminal: bool,
    terminal_only: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireRow {
    phase: WirePhase,
    started_ms: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    ended_ms: Option<u64>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WirePhase {
    Starting,
    Running,
    Stopping,
    Orphaned,
    Stopped,
    Exited,
    Failed,
}

impl From<WirePhase> for Phase {
    fn from(phase: WirePhase) -> Self {
        match phase {
            WirePhase::Starting => Self::Starting,
            WirePhase::Running => Self::Running,
            WirePhase::Stopping => Self::Stopping,
            WirePhase::Orphaned => Self::Orphaned,
            WirePhase::Stopped => Self::Stopped,
            WirePhase::Exited => Self::Exited,
            WirePhase::Failed => Self::Failed,
        }
    }
}

fn lower_hex_32(text: &str) -> Option<[u8; 32]> {
    let text = text.as_bytes();
    if text.len() != 64 {
        return None;
    }
    let nibble = |b| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut key = [0_u8; 32];
    for (i, chunk) in text.chunks_exact(2).enumerate() {
        key[i] = nibble(chunk[0])? << 4 | nibble(chunk[1])?;
    }
    Some(key)
}

impl WireScope {
    fn decode(self) -> Option<Scope> {
        Some(Scope {
            owner_key: lower_hex_32(&self.owner_key)?,
            workspace_key: lower_hex_32(&self.workspace_key)?,
        })
    }
}

#[derive(Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "state"
)]
enum Receipt {
    Unavailable,
    Stale,
    Observed {
        observed_ms: u64,
        count: usize,
        positions: Vec<usize>,
    },
}

#[derive(Serialize)]
struct Response {
    version: u8,
    mode: Mode,
    receipt: Receipt,
}

fn select(body: Body) -> Option<Receipt> {
    let Body {
        admitted_scope,
        now_ms,
        selection,
        observation,
    } = body;
    let admitted = admitted_scope.decode()?;
    // This installed route qualifies only the active stock view. Canonical
    // Rust still receives terminal rows so it owns their exclusion itself.
    if now_ms > MAX_SAFE_MS
        || selection.include_terminal
        || selection.terminal_only
        || selection.phase.is_some_and(|phase| {
            matches!(
                phase,
                WirePhase::Stopped | WirePhase::Exited | WirePhase::Failed
            )
        })
        || selection
            .limit
            .is_some_and(|limit| !(1..=500).contains(&limit))
    {
        return None;
    }
    let selection = Selection {
        phase: selection.phase.map(Phase::from),
        include_terminal: selection.include_terminal,
        terminal_only: selection.terminal_only,
        limit: selection.limit,
    };
    let Observation::Observed {
        scope,
        observed_ms,
        expires_ms,
        rows,
    } = observation
    else {
        return Some(Receipt::Unavailable);
    };
    let scope = scope.decode()?;
    if observed_ms > MAX_SAFE_MS
        || expires_ms > MAX_SAFE_MS
        || rows.len() > MAX_ROWS
        || rows
            .iter()
            .any(|r| r.started_ms > MAX_SAFE_MS || r.ended_ms.is_some_and(|end| end > MAX_SAFE_MS))
    {
        return Some(Receipt::Unavailable);
    }
    // The pure model needs unique names for stable results. Derive them from
    // this array's ordinals only. Never accept or read a process identifier.
    let ids: Vec<_> = (0..rows.len()).map(|i| format!("proc_{i:020}")).collect();
    let records: Vec<_> = rows
        .into_iter()
        .zip(&ids)
        .map(|(row, id)| Record {
            scope,
            row: Row {
                id,
                phase: row.phase.into(),
                started_ms: row.started_ms,
                ended_ms: row.ended_ms,
            },
        })
        .collect();
    let snapshot = Snapshot::Observed {
        scope,
        observed_ms,
        expires_ms,
        records: &records,
    };
    Some(
        match project_process_list(admitted, snapshot, now_ms, selection) {
            Projection::Unavailable => Receipt::Unavailable,
            Projection::Stale => Receipt::Stale,
            Projection::Observed { observed_ms, rows } => {
                let positions = rows
                    .into_iter()
                    .map(|row| {
                        let index: usize = row.id.strip_prefix("proc_")?.parse().ok()?;
                        (ids.get(index)?.as_str() == row.id).then_some(index)
                    })
                    .collect::<Option<Vec<_>>>()?;
                Receipt::Observed {
                    observed_ms,
                    count: positions.len(),
                    positions,
                }
            }
        },
    )
}

fn project(input: impl Read, size: usize) -> Option<Vec<u8>> {
    if !(1..=BODY_CAP).contains(&size) {
        return None;
    }
    let bytes = read_exact_end(input, size)?;
    let body = serde_json::from_slice(&bytes).ok()?;
    let mut output = serde_json::to_vec(&Response {
        version: VERSION,
        mode: Mode::ProcessList,
        receipt: select(body)?,
    })
    .ok()?;
    if output.len() >= RESPONSE_CAP {
        return None;
    }
    output.push(b'\n');
    Some(output)
}

pub(super) fn response(control: Request) -> Option<Vec<u8>> {
    let Request {
        mode: Mode::ProcessList,
        body_bytes,
        ..
    } = control;
    project(admitted_stream()?, body_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn body() -> Value {
        let scope = json!({"ownerKey":"1".repeat(64),"workspaceKey":"a".repeat(64)});
        json!({
            "admittedScope":scope,
            "observation":{
                "state":"observed","scope":scope,"observedMs":900,"expiresMs":920,
                "rows":[
                    {"phase":"stopped","startedMs":899,"endedMs":900},
                    {"phase":"running","startedMs":700,"endedMs":null},
                    {"phase":"starting","startedMs":800,"endedMs":null},
                    {"phase":"running","startedMs":800,"endedMs":null},
                    {"phase":"orphaned","startedMs":500,"endedMs":null}
                ]
            },
            "nowMs":910,
            "selection":{"phase":null,"includeTerminal":false,"terminalOnly":false,"limit":3}
        })
    }

    fn value(body: &Value) -> Option<Value> {
        let bytes = serde_json::to_vec(body).unwrap();
        serde_json::from_slice(&project(bytes.as_slice(), bytes.len())?).ok()
    }

    fn receipt(state: &str) -> Value {
        json!({"version":VERSION,"mode":"processList","receipt":{"state":state}})
    }

    #[test]
    fn projects_only_stable_ordered_positions_and_count() {
        let mut b = body();
        let actual = value(&b).unwrap();
        assert_eq!(
            actual,
            json!({"version":VERSION,"mode":"processList",
            "receipt":{"state":"observed","observedMs":900,"count":3,"positions":[2,3,1]}})
        );
        b["selection"]["phase"] = json!("orphaned");
        assert_eq!(value(&b).unwrap()["receipt"]["positions"], json!([4]));
    }

    #[test]
    fn empty_stale_unavailable_and_inconsistent_scopes_never_alias() {
        let mut b = body();
        b["observation"]["rows"] = json!([]);
        assert_eq!(
            value(&b).unwrap()["receipt"],
            json!({"state":"observed","observedMs":900,"count":0,"positions":[]})
        );
        b["nowMs"] = json!(920);
        assert_eq!(value(&b), Some(receipt("stale")));
        b["observation"]["scope"]["ownerKey"] = json!("2".repeat(64));
        assert_eq!(value(&b), Some(receipt("unavailable")));
        b["observation"] = json!({"state":"unavailable"});
        assert_eq!(value(&b), Some(receipt("unavailable")));
        b = body();
        b["observation"]["rows"][0]["startedMs"] = json!(MAX_SAFE_MS + 1);
        assert_eq!(value(&b), Some(receipt("unavailable")));
    }

    #[test]
    fn rejects_extra_authority_and_unsupported_or_inexact_frames() {
        use crate::{Request as Control, request};
        let control =
            |version| format!(r#"{{"version":{version},"mode":"processList","bodyBytes":12}}"#);
        assert!(matches!(
            request(control(VERSION).as_bytes()),
            Some(Control::ProcessList(_))
        ));
        assert!(request(control(VERSION - 1).as_bytes()).is_none());
        let mut b = body();
        b["observation"]["rows"][1]["pid"] = json!(123);
        assert!(value(&b).is_none());
        b = body();
        b["observation"]["rows"][1]
            .as_object_mut()
            .unwrap()
            .remove("endedMs");
        assert!(value(&b).is_none());
        b = body();
        b["selection"]["includeTerminal"] = json!(true);
        assert!(value(&b).is_none());
        b = body();
        b["selection"]["phase"] = json!("exited");
        assert!(value(&b).is_none());
        let bytes = serde_json::to_vec(&body()).unwrap();
        for size in [0, bytes.len() - 1, bytes.len() + 1, BODY_CAP + 1] {
            assert!(project(bytes.as_slice(), size).is_none());
        }
    }
}
