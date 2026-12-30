//! Inventory only. The service's normal tools/call authenticates the saved
//! local bearer and scopes the result by both principal and workspace. Never
//! enumerate the global driver registry or request a page, handle or preview.
use super::{
    Checked, Invalid, Owner, Route, ServiceSupervisor, Unavailable, read_saved_auth, valid_alias,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

const REQUEST_ID: &str = "desktop-browser-status";
const PROTOCOL: &str = "2026-07-28";
pub(super) const LIMIT: usize = 256 * 1024;

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    session_count: usize,
    tab_count: usize,
    handoff_count: usize,
}

impl ServiceSupervisor {
    pub fn browser_status(&mut self, state: &Path, alias: &str) -> Checked<BrowserStatus> {
        if !valid_alias(alias) {
            return Err(Invalid);
        }
        let owner = Owner::current(self)?;
        let token = read_saved_auth(state).map_err(|_| Unavailable)?;
        let (_, reply) = owner.exchange(self, Route::Browser(&token, alias))?;
        project(alias, &reply)
    }
}

// The two independent inventory calls share bounded MCP framing. Only
// these fixed names and arguments can enter the authenticated request.
pub(super) fn request(port: u16, route: &Route<'_>) -> Checked<String> {
    let (token, alias, name, id) = match route {
        Route::Browser(token, alias) => (*token, *alias, "relai_browser", REQUEST_ID),
        Route::RunningCommands(token, alias) => (
            *token,
            *alias,
            "relai_process",
            super::running_commands::REQUEST_ID,
        ),
        _ => return Err(Invalid),
    };
    if !valid_alias(alias)
        || token.is_empty()
        || token.len() > 4096
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Invalid);
    }
    let arguments = match route {
        Route::Browser(..) => json!({"workspace":alias,"action":"status","independent":true}),
        Route::RunningCommands(..) => super::running_commands::arguments(alias),
        _ => return Err(Invalid),
    };
    let body = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
        "name":name,"arguments":arguments,
        "_meta":{"io.modelcontextprotocol/protocolVersion":PROTOCOL,
        "io.modelcontextprotocol/clientInfo":{"name":"relai-desktop","version":env!("CARGO_PKG_VERSION")},
        "io.modelcontextprotocol/clientCapabilities":{}}
    }}).to_string();
    Ok(format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Authorization: Bearer {token}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: {PROTOCOL}\r\n\
         MCP-Method: tools/call\r\nMCP-Name: {name}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ))
}

// The SDK's fixed JSON reply is normally chunked. Reject mixed framing,
// trailers, missing terminators and extra responses on this one-shot socket.
pub(super) fn response(headers: &[httparse::Header<'_>], mut data: &[u8]) -> Checked<Value> {
    let mut framing = headers.iter().filter(|h| {
        h.name.eq_ignore_ascii_case("content-length")
            || h.name.eq_ignore_ascii_case("transfer-encoding")
    });
    let first = framing.next().ok_or(Unavailable)?;
    if framing.next().is_some()
        || headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("content-encoding"))
    {
        return Err(Unavailable);
    }
    let mut decoded = Vec::new();
    if first.name.eq_ignore_ascii_case("content-length") {
        if first.value != data.len().to_string().as_bytes() {
            return Err(Unavailable);
        }
    } else if first.value.eq_ignore_ascii_case(b"chunked") {
        loop {
            let httparse::Status::Complete((prefix, len)) =
                httparse::parse_chunk_size(data).map_err(|_| Unavailable)?
            else {
                return Err(Unavailable);
            };
            let len = usize::try_from(len).map_err(|_| Unavailable)?;
            let (chunk, rest) = data[prefix..].split_at_checked(len).ok_or(Unavailable)?;
            data = rest.strip_prefix(b"\r\n").ok_or(Unavailable)?;
            if chunk.is_empty() {
                if !data.is_empty() {
                    return Err(Unavailable);
                }
                return serde_json::from_slice(&decoded).map_err(|_| Unavailable);
            }
            decoded.extend_from_slice(chunk);
        }
    } else {
        return Err(Unavailable);
    }
    serde_json::from_slice(data).map_err(|_| Unavailable)
}

fn project(alias: &str, reply: &Value) -> Checked<BrowserStatus> {
    let result = &reply["result"];
    let body = &result["structuredContent"];
    if reply["jsonrpc"] != "2.0"
        || reply["id"] != REQUEST_ID
        || reply.get("error").is_some()
        || result["isError"] != false
        || result["resultType"] != "complete"
        || body["ok"] != true
        || body["workspace"] != alias
        || body["action"] != "status"
        || body.get("work_id").is_some()
        || body.get("sessionId").is_some()
    {
        return Err(Unavailable);
    }
    // The connector omits empty arrays but never omits activeSessionCount.
    let sessions = match body.get("sessions") {
        Some(Value::Array(rows)) => rows.as_slice(),
        None => &[],
        _ => return Err(Unavailable),
    };
    if sessions.len() > 8 || body["activeSessionCount"].as_u64() != Some(sessions.len() as u64) {
        return Err(Unavailable);
    }
    let mut status = BrowserStatus {
        session_count: sessions.len(),
        tab_count: 0,
        handoff_count: 0,
    };
    for row in sessions {
        status.tab_count += row["tabCount"]
            .as_u64()
            .filter(|n| *n <= 8)
            .ok_or(Unavailable)? as usize;
        if !row["handoff"].is_null() {
            if row["handoff"]["active"] != true {
                return Err(Unavailable);
            }
            status.handoff_count += 1;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_independent_browser_inventory_can_be_requested() {
        let wire = Route::Browser("fixture-token", "A.b-1")
            .encode(1222)
            .unwrap();
        let (headers, payload) = wire.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:1222\r\n"));
        assert!(headers.contains("\r\nAuthorization: Bearer fixture-token\r\n"));
        let request: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(request["method"], "tools/call");
        assert_eq!(request["params"]["name"], "relai_browser");
        assert_eq!(
            request["params"]["arguments"],
            json!({"workspace":"A.b-1","action":"status","independent":true})
        );
        for bad in [
            "",
            ".",
            "@filesystem",
            "alpha/secret",
            "alpha\r\nOrigin: injected",
        ] {
            assert!(Route::Browser("token", bad).encode(1222).is_err());
        }
        assert!(
            Route::Browser("token\r\nInjected: true", "A")
                .encode(1222)
                .is_err()
        );
    }

    #[test]
    fn only_verified_project_counts_cross_the_bridge() {
        let reply = json!({"jsonrpc":"2.0","id":REQUEST_ID,"result":{"isError":false,"resultType":"complete",
            "structuredContent":{"ok":true,"workspace":"A","action":"status","activeSessionCount":2,
            "sessions":[{"tabCount":3,"sessionId":"private","handoff":{"active":true,"reason":"private"}},
                        {"tabCount":1,"profile":"private","url":"private","activeTabId":"private"}]}}});
        assert_eq!(
            serde_json::to_value(project("A", &reply).unwrap()).unwrap(),
            json!({"sessionCount":2,"tabCount":4,"handoffCount":1})
        );
        assert!(project("B", &reply).is_err());
        for (key, value) in [
            ("/id", json!("foreign")),
            ("/result/isError", json!(true)),
            ("/result/resultType", json!("pending")),
            ("/result/structuredContent/action", json!("start")),
            ("/result/structuredContent/activeSessionCount", json!(1)),
            ("/result/structuredContent/sessions/0/tabCount", json!(9)),
            (
                "/result/structuredContent/sessions/0/handoff/active",
                json!("true"),
            ),
        ] {
            let mut invalid = reply.clone();
            *invalid.pointer_mut(key).unwrap() = value;
            assert!(project("A", &invalid).is_err());
        }
    }

    #[test]
    fn browser_requires_one_complete_bounded_json_reply() {
        let route = Route::Browser("token", "A");
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n";
        assert_eq!(
            route.decode(raw.as_bytes(), Unavailable).unwrap().1,
            json!({})
        );
        for bad in [
            raw.replace("200 OK", "302 Found"),
            raw.replace("200 OK", "401 Denied"),
            raw.replace("application/json", "text/event-stream"),
            raw.replace("chunked", "chunked\r\nContent-Length: 2"),
            raw.replace("chunked", "chunked\r\nTransfer-Encoding: chunked"),
            raw.replace("1\r\n{", "1000000000\r\n{"),
            raw.trim_end().into(),
            format!("{raw}{raw}"),
        ] {
            assert!(route.decode(bad.as_bytes(), Unavailable).is_err());
        }
    }
}
