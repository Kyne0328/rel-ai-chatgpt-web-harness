//! Public-shaped activity receipts over a closed snapshot; no authentication or transport.
use crate::history_events::{Cursor, HistoryReader, Result};
use crate::history_tasks::redact_display_text;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BAD_CURSOR: &str = "Invalid history cursor for this principal, workspace, kind, or taskId. Start a new history page without cursor.";

fn encode(cursor: &Value, scope: &str) -> Result<String> {
    if cursor.is_null() {
        return Ok(String::new());
    }
    let c = Cursor::parse(cursor)?;
    // The cursor is encoded, not encrypted. Do not send known credential markers in sort keys.
    if c.task != redact_display_text(&c.task) || c.stamp != redact_display_text(&c.stamp) {
        return Err("Unsafe activity sort key; cannot return its pagination cursor.".into());
    }
    // 1.3.0 cursor is a base64url JSON object, in this *insertion* order.
    Ok(URL_SAFE_NO_PAD.encode(format!(
        r#"{{"scope":{},"cursor":{{"eventTimestamp":{},"taskUpdatedAtMs":{},"taskId":{},"eventIndex":{}}}}}"#,
        serde_json::to_string(scope)?,serde_json::to_string(&c.stamp)?,c.updated_ms,
        serde_json::to_string(&c.task)?,c.index
    )))
}
fn decode(value: &str, scope: &str) -> Result<Cursor> {
    if value.len() > 4096 {
        return Err(BAD_CURSOR.into());
    }
    let json: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(value).map_err(|_| BAD_CURSOR)?)
            .map_err(|_| BAD_CURSOR)?;
    if json["scope"] != scope {
        return Err(BAD_CURSOR.into());
    }
    Cursor::parse(&json["cursor"]).map_err(|_| BAD_CURSOR.into())
}
fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}
fn head(s: &str, limit: usize) -> &str {
    if s.len() <= limit {
        s
    } else {
        s[..s.floor_char_boundary(limit)].trim_end_matches('\u{fffd}')
    }
}
fn display(v: &Value, limit: usize) -> String {
    head(&redact_display_text(&scalar(v)), limit).to_owned()
}
fn otherwise<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if a.is_null()
        || a.as_str() == Some("")
        || a.as_bool() == Some(false)
        || a.as_f64() == Some(0.0)
    {
        b
    } else {
        a
    }
}
fn receipt(entry: &Value) -> Value {
    let mut result = json!({"receiptTruncated":true});
    for key in [
        "operationId",
        "work_id",
        "eventId",
        "workspace",
        "status",
        "tool",
        "timestamp",
        "cursor",
    ] {
        if let Some(v) = entry.get(key) {
            result[key] = if key != "cursor" {
                json!(head(v.as_str().unwrap_or_default(), 160))
            } else {
                v.clone()
            };
        }
    }
    result
}
fn size(v: &Value) -> Result<usize> {
    Ok(serde_json::to_vec(v)?.len())
}
fn bound(mut value: Value, budget: usize) -> Result<Value> {
    let bytes = size(&value)?;
    if bytes <= budget {
        return Ok(value);
    }
    value["truncated"] = true.into();
    value["originalBytes"] = bytes.into();
    for entry in value["entries"].as_array_mut().expect("created array") {
        if size(entry)? > budget / 2 {
            *entry = receipt(entry);
        }
    }
    while value["entries"].as_array().expect("created array").len() > 1 && size(&value)? > budget {
        let list = value["entries"].as_array_mut().expect("created array");
        list.pop();
        value["cursor"] = list.last().expect("retained entry")["cursor"].clone();
        value["hasMore"] = true.into();
    }
    if size(&value)? <= budget {
        return Ok(value);
    }
    let item = value["entries"].get(0).map(receipt);
    let mut compact = json!({"ok":true,"truncated":true,"originalBytes":bytes,"kind":"activity",
        "workspace":head(value["workspace"].as_str().unwrap_or_default(),160),
        "cursor":item.as_ref().map(|v|&v["cursor"]),"hasMore":item.is_some() || value["hasMore"]==true,
        "entries":item.into_iter().collect::<Vec<_>>()});
    if size(&compact)? > budget {
        compact["entries"] = json!([]);
        compact["cursor"] = Value::Null;
        compact["hasMore"] = true.into();
        compact["nextAction"] =
            "Page cannot fit. Increase maxResponseBytes and restart without cursor.".into();
    }
    Ok(compact)
}
impl HistoryReader {
    pub fn activity_page(
        &self,
        workspace: &str,
        principal: &str,
        task: Option<&str>,
        limit: usize,
        cursor: Option<&str>,
        max_bytes: Option<usize>,
    ) -> Result<Value> {
        let workspace = workspace.trim();
        if workspace.is_empty()
            || workspace.len() > 512
            || principal.trim().is_empty()
            || principal.len() > 512
            || task.is_some_and(|s| s.len() > 512)
        {
            return Err("An explicit bounded workspace and principal scope are required.".into());
        }
        let scope = URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&json!([
            workspace,
            principal,
            "activity",
            task.unwrap_or("")
        ]))?));
        let cursor = cursor
            .filter(|v| !v.is_empty())
            .map(|v| decode(v, &scope))
            .transpose()?;
        let raw = self.page(
            workspace,
            principal,
            task,
            if limit == 0 { 20 } else { limit.min(100) },
            cursor.as_ref(),
        )?;
        let mut entries = Vec::new();
        for e in raw["items"].as_array().ok_or("Missing activity rows.")? {
            let c = &e["_pageCursor"];
            let tool = if e["tool"].is_object() {
                &e["tool"]["name"]
            } else {
                &e["tool"]
            };
            entries.push(json!({
                "eventId":display(otherwise(&e["eventId"],&e["id"]),200),"operationId":display(&e["operationId"],200),
                // Project from scoped SQLite identity, not an untrusted per-event override.
                "work_id":display(&c["taskId"],200),"workspace":workspace,
                "timestamp":display(otherwise(&e["timestamp"],&e["at"]),200),"tool":display(tool,200),
                "status":display(&e["status"],200),"summary":display(otherwise(&e["summary"],&e["title"]),600),
                "errorCode":display(otherwise(&e["errorCode"],&e["metadata"]["errorCode"]),200),
                "cursor":encode(c,&scope)?
            }));
        }
        let budget = max_bytes
            .filter(|n| *n >= 2048)
            .unwrap_or(16384)
            .min(512 * 1024)
            - 1024;
        bound(
            json!({"ok":true,"workspace":workspace,"kind":"activity","entries":entries,
            "cursor":encode(&raw["cursor"],&scope)?,"hasMore":raw["hasMore"]}),
            budget,
        )
    }
}
