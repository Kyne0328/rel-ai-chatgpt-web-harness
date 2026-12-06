//! Task summary DTOs for fixture snapshots. Authenticate and authorize upstream.
use crate::history_events::{HistoryReader, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use regex::Regex;
use rusqlite::params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use url::Url;

impl HistoryReader {
    pub fn task_page(
        &self,
        workspace: &str,
        principal: &str,
        limit: usize,
        cursor: Option<&str>,
        max_response_bytes: Option<usize>,
    ) -> Result<Value> {
        if workspace.trim().is_empty() || principal.trim().is_empty() {
            return Err("An explicit workspace and principal scope are required.".into());
        }
        let scope = URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&json!([
            workspace, principal, "tasks", ""
        ]))?));
        let cursor = cursor
            .filter(|v| !v.is_empty())
            .map(|v| decode_cursor(v, &scope))
            .transpose()?;
        let limit = if limit == 0 { 20 } else { limit.min(100) };
        let mut stmt = self.0.prepare(
            "SELECT id,updated_at_ms,CASE WHEN length(CAST(payload AS BLOB))<=1048576 THEN payload END
             FROM task_history_summaries
             WHERE workspace=?1 AND COALESCE(json_extract(payload,'$.principalFingerprint'),'')=?2
               AND (?3 IS NULL OR updated_at_ms< ?3 OR (updated_at_ms=?3 AND id> ?4))
             ORDER BY updated_at_ms DESC,id ASC LIMIT ?5",
        )?;
        let mut rows = stmt.query(params![
            workspace,
            principal,
            cursor.as_ref().map(|c| c.0),
            cursor.as_ref().map(|c| &c.1),
            limit + 1
        ])?;
        let mut tasks = Vec::new();
        let mut page_cursor = String::new();
        let mut seen_bytes = 0;
        for _ in 0..limit {
            let Some(row) = rows.next()? else { break };
            let id = row.get_ref(0)?.as_str()?;
            let stamp: i64 = row.get(1)?;
            page_cursor = encode_cursor(stamp, id, &scope)?;
            let raw = row
                .get_ref(2)?
                .as_str()
                .map_err(|_| "Task summary exceeds its limit or is not text.")?;
            seen_bytes += raw.len();
            if seen_bytes > 4 * 1024 * 1024 {
                return Err("Task page exceeds its read budget; request fewer rows.".into());
            }
            let Ok(task) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            if let Some(task) = summary(&task, id, workspace, &page_cursor) {
                tasks.push(task);
            }
        }
        let has_more = rows.next()?.is_some();
        let mut response = json!({"ok":true,"workspace":workspace,"kind":"tasks","tasks":tasks,
            "cursor":page_cursor,"hasMore":has_more});
        let budget = max_response_bytes
            .filter(|&v| v >= 2048)
            .unwrap_or(16384)
            .min(512 * 1024)
            - 1024;
        let full_size = serde_json::to_vec(&response)?.len();
        if full_size > budget {
            response["truncated"] = json!(true);
            response["originalBytes"] = json!(full_size);
            while serde_json::to_vec(&response)?.len() > budget {
                let entries = response["tasks"].as_array_mut().expect("task array");
                if entries.pop().is_none() {
                    return Err("Task page cannot fit. Increase maxResponseBytes and restart without cursor.".into());
                }
                response["cursor"] = entries
                    .last()
                    .map(|entry| entry["cursor"].clone())
                    .unwrap_or(Value::Null);
                response["hasMore"] = json!(true);
            }
        }
        Ok(response)
    }
}

fn encode_cursor(stamp: i64, id: &str, scope: &str) -> Result<String> {
    if id.len() > 512 {
        return Err("Task identifier exceeds its size limit.".into());
    }
    Ok(URL_SAFE_NO_PAD.encode(format!(
        r#"{{"scope":{},"cursor":{{"updatedAtMs":{},"id":{}}}}}"#,
        serde_json::to_string(scope)?,
        stamp,
        serde_json::to_string(id)?
    )))
}

fn decode_cursor(text: &str, scope: &str) -> Result<(i64, String)> {
    let invalid = "Invalid history cursor for this principal, workspace, kind, or taskId. Start a new history page without cursor.";
    if text.len() > 4096 {
        return Err(invalid.into());
    }
    let decoded: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(text).map_err(|_| invalid)?)
            .map_err(|_| invalid)?;
    let cursor = &decoded["cursor"];
    if decoded["scope"].as_str() != Some(scope) {
        return Err(invalid.into());
    }
    let stamp = cursor["updatedAtMs"]
        .as_i64()
        .filter(|&v| v > 0)
        .ok_or(invalid)?;
    let id = cursor["id"]
        .as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 512)
        .ok_or(invalid)?;
    Ok((stamp, id.into()))
}

fn summary(task: &Value, id: &str, workspace: &str, cursor: &str) -> Option<Value> {
    if (task["version"].as_f64() != Some(3.0)
        && task["version"]
            .as_str()
            .and_then(|v| v.trim().parse::<f64>().ok())
            != Some(3.0))
        || !["id", "taskId", "sessionId"]
            .into_iter()
            .all(|key| task[key].as_str() == Some(id))
        || id.is_empty()
    {
        return None;
    }
    let title = sanitize_title(task["title"].as_str().unwrap_or_default());
    // Timestamps are strings in the released task DTO. No arbitrary objects cross this boundary.
    let string = |key: &str| task[key].as_str().unwrap_or_default();
    let updated = string("updatedAt");
    Some(
        json!({"work_id":utf8_head(id,200),"workspace":workspace,"title":title,
        "status":historical_status(task),"updatedAt":utf8_head(if updated.is_empty(){string("lastActivityAt")}else{updated},200),
        "startedAt":utf8_head(string("startedAt"),200),"endedAt":utf8_head(string("endedAt"),200),
        "cursor":cursor}),
    )
}

fn utf8_head(value: &str, max: usize) -> &str {
    &value[..value.floor_char_boundary(value.len().min(max))]
}

fn historical_status(task: &Value) -> &'static str {
    let string = |key: &str| task[key].as_str().unwrap_or_default();
    let complete = task["completionKnown"] == true;
    let cancelled = !string("cancellationInitiator").trim().is_empty();
    let end_reason = string("endReason");
    if !complete && !cancelled && end_reason == "inactivity_window" {
        return "inactive";
    }
    let status = STATUS_DELIMITERS
        .replace_all(string("status").trim(), "_")
        .to_lowercase();
    match status.as_str() {
        "inactive" if complete => "completed",
        "inactive" if cancelled => "cancelled",
        "inactive" if task["terminal"] == true || end_reason == "terminal_failure" => "failed",
        "queued" => "queued",
        "working" | "active" | "running" => "running",
        "waiting" | "settling" | "open" | "planning" => "planning",
        "approval" | "awaiting_approval" | "waiting_for_approval" => "waiting_for_approval",
        "blocked" => "blocked",
        "validating" => "validating",
        "validation_failed" => "validation_failed",
        "inactive" => "inactive",
        "completed_with_warnings" | "completed" => "completed",
        "failed" => "failed",
        "cancelled" => "cancelled",
        "attention" if !complete => "failed",
        "expired" if !complete => "inactive",
        _ if complete => "completed",
        _ if ["failures", "failedToolCallCount"]
            .iter()
            .any(|key| task[*key].as_f64().unwrap_or_default() > 0.0)
            || !string("errorSummary").trim().is_empty()
            || !string("error").trim().is_empty()
            || string("lastOutcome").eq_ignore_ascii_case("failed")
            || task["ok"] == false =>
        {
            "failed"
        }
        _ if !string("endedAt").is_empty() || !string("completedAt").is_empty() => "cancelled",
        _ => "planning",
    }
}

static STATUS_DELIMITERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s-]+").unwrap());
static DISPLAY_RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
    (r"(?is)-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----.*?-----END (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----", "[redacted-private-key]"),
    (r"(?i)\b(Authorization)\s*:\s*(Bearer|Basic)\s+[^\s,;]+", "$1: $2 [redacted]"),
    (r"(?i)\b(Set-Cookie|Cookie)\s*:\s*[^\r\n]+", "$1: [redacted]"),
    (r"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=:-]{6,}", "$1 [redacted]"),
    (r#"(?i)\b(api[_-]?key|token|access[_-]?token|refresh[_-]?token|session[_-]?token|auth[_-]?token|client[_-]?secret|password|passwd|authorization[_-]?code|approval[_-]?code|cookie|set-cookie|secret)\b\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#, "$1=[redacted]"),
    (r#"\b([A-Z][A-Z0-9_]*(?:TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|PRIVATE_KEY|AUTH_CODE|CLIENT_SECRET)[A-Z0-9_]*)\s*=\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#, "$1=[redacted]"),
].into_iter().map(|(rule,replacement)| (Regex::new(rule).unwrap(),replacement)).collect()
});
static HTTP_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>"')\]]+"#).unwrap());
static SENSITIVE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)token|secret|password|authorization|cookie|credential|private.?key|environment|command.?env|approval|content|stdout|stderr|output|prompt|header").unwrap()
});
static SENSITIVE_HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)token|secret|password|credential|code").unwrap());

fn sanitize_url(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return "[redacted-url]".into();
    };
    if url.set_username("").is_err() || url.set_password(None).is_err() {
        return "[redacted-url]".into();
    }
    let pairs = url.query_pairs().into_owned().collect::<Vec<_>>();
    if pairs.iter().any(|(k, _)| SENSITIVE_KEY.is_match(k)) {
        let mut filtered = Vec::new();
        for (key, val) in &pairs {
            if SENSITIVE_KEY.is_match(key) {
                if !filtered.iter().any(|(seen, _)| seen == key) {
                    filtered.push((key.clone(), "[redacted]".to_owned()));
                }
            } else {
                filtered.push((key.clone(), val.clone()));
            }
        }
        url.query_pairs_mut().clear().extend_pairs(filtered);
    }
    if url
        .fragment()
        .is_some_and(|text| SENSITIVE_HASH.is_match(text))
    {
        url.set_fragment(Some("[redacted]"));
    }
    url.into()
}

pub(super) fn redact_display_text(text: &str) -> String {
    let mut clean = text.to_owned();
    for (rule, replacement) in DISPLAY_RULES.iter() {
        clean = rule.replace_all(&clean, *replacement).into_owned();
    }
    HTTP_URL
        .replace_all(&clean, |cap: &regex::Captures| sanitize_url(&cap[0]))
        .into_owned()
}

fn sanitize_title(title: &str) -> String {
    let clean = redact_display_text(utf8_head(title, 100_000));
    let clean = clean
        .chars()
        .map(|c| {
            if c <= '\u{1f}' || c == '\u{7f}' || c == '\u{feff}' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.encode_utf16().count() <= 100 {
        return clean;
    }
    let mut n = 0;
    let head = clean
        .chars()
        .take_while(|c| {
            n += c.len_utf16();
            n <= 99
        })
        .collect::<String>();
    format!("{}…", head.trim_end())
}
