//! Syntactic Chat-link correlation for synthetic input only; no loading of a
//! stored link, task, conversation, principal, credential, or tool authority.
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn valid(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn ids(work: &str, link: &str) -> Option<Value> {
    if valid(work, 1, 128) && valid(link, 32, 32) {
        Some(json!({"workId":work,"linkId":link}))
    } else {
        None
    }
}

fn check_uri(uri: &str) -> Option<Value> {
    let (work, link) = uri.strip_prefix("relai://chat-link/")?.split_once('/')?;
    ids(work, link)
}

fn markers(input: &str) -> Vec<Value> {
    let utf16: Vec<u16> = input.encode_utf16().collect();
    let view = if utf16.len() > 16_384 {
        let mut sample = utf16[..8192].to_vec();
        sample.push(10);
        sample.extend_from_slice(&utf16[utf16.len() - 8192..]);
        String::from_utf16_lossy(&sample)
    } else {
        input.to_owned()
    };
    view.split('\n')
        .filter_map(|line| {
            let rest = line.strip_prefix("Rel.AI Goal pairing: ")?;
            let (work, link) = rest.split_once(':')?;
            let link = link
                .split(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}')
                .next()?;
            ids(work, link)
        })
        .take(8)
        .collect()
}

fn call(v: &Value) -> Value {
    let rejected = || json!({"ok":false,"code":"INVALID_FIXTURE_CORRELATION_INPUT"});
    if !v
        .as_object()
        .is_some_and(|m| m.len() == 2 && m.contains_key("value"))
    {
        return rejected();
    }
    let Some(text) = v["value"].as_str() else {
        return rejected();
    };
    let projection = match v["operation"].as_str() {
        Some("parseUri") => json!(check_uri(text)),
        Some("parseMarkers") => json!(markers(text)),
        _ => return rejected(),
    };
    json!({"ok":true,"projection":projection,"authorizesAction":false})
}

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--synthetic-stdin"))
        || std::env::args_os().nth(2).is_some()
    {
        std::process::exit(2);
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut frame = Vec::new();
    for _ in 0..128 {
        frame.clear();
        if (&mut input)
            .take(128 * 1024 + 1)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            break;
        }
        if frame.len() > 128 * 1024 {
            writeln!(
                output,
                "{}",
                json!({"ok":false,"code":"OVERSIZED_FIXTURE_INPUT"})
            )?;
            break;
        }
        let result = serde_json::from_slice(&frame)
            .map(|v| call(&v))
            .unwrap_or_else(|_| json!({"ok":false,"code":"INVALID_FIXTURE_CORRELATION_INPUT"}));
        writeln!(output, "{result}")?;
    }
    Ok(())
}
