//! Explicitly opted-in serial console actions for the native stdio MCP connection.
//! One connection owns its sessions; raw terminal bytes never enter Work/Activity.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use relai_serial::{Fault, FlowSetting, ParitySetting, PortGrant, Sessions, Settings};
use serde_json::{Map, Value, json};

pub const NAME: &str = "relai_serial";
const INVALID: &str = "SERIAL_INVALID_ARGUMENT";
const DENIED: &str = "SERIAL_ACCESS_DENIED";
const PRINCIPAL: &str = "local-stdio";

pub fn enabled(cfg: &Value) -> bool {
    cfg["deviceAccess"]["serial"]["enabled"] == true
}

pub fn tool() -> Value {
    json!({"name":NAME,"description":"Authorized projectless local serial console. Select a configured port, read and write bounded binary data, or close a session. Raw console content is not retained in task history.",
    "inputSchema":{"type":"object","required":["action"],"additionalProperties":false,
    "properties":{
        "action":{"type":"string","enum":["list","open","read","write","status","close"]},
        "port":{"type":"string","minLength":1,"maxLength":260},
        "baudRate":{"type":"integer","minimum":300,"maximum":4000000},
        "dataBits":{"type":"integer","minimum":5,"maximum":8},
        "stopBits":{"type":"integer","enum":[1,2]},
        "parity":{"type":"string","enum":["none","odd","even"]},
        "flowControl":{"type":"string","enum":["none","software","hardware"]},
        "timeoutMs":{"type":"integer","minimum":20,"maximum":2000},
        "sessionId":{"type":"string","minLength":36,"maxLength":36},
        "maxBytes":{"type":"integer","minimum":1,"maximum":65536},
        "dataBase64":{"type":"string","maxLength":87384}
    }}})
}

fn only(args: &Map<String, Value>, names: &[&str]) -> Result<(), &'static str> {
    if args.keys().all(|key| names.contains(&key.as_str())) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn text<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, &'static str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)
}
fn number(args: &Map<String, Value>, key: &str, default: u64) -> Result<u64, &'static str> {
    args.get(key)
        .map_or(Ok(default), |v| v.as_u64().ok_or(INVALID))
}

fn settings(args: &Map<String, Value>) -> Result<Settings, &'static str> {
    let d = Settings::default();
    let baud_rate =
        u32::try_from(number(args, "baudRate", d.baud_rate.into())?).map_err(|_| INVALID)?;
    let data_bits =
        u8::try_from(number(args, "dataBits", d.data_bits.into())?).map_err(|_| INVALID)?;
    let stop_bits =
        u8::try_from(number(args, "stopBits", d.stop_bits.into())?).map_err(|_| INVALID)?;
    let timeout_ms = number(args, "timeoutMs", d.timeout_ms)?;
    let parity = match args.get("parity") {
        None => d.parity,
        Some(Value::String(s)) if s == "none" => ParitySetting::None,
        Some(Value::String(s)) if s == "odd" => ParitySetting::Odd,
        Some(Value::String(s)) if s == "even" => ParitySetting::Even,
        _ => return Err(INVALID),
    };
    let flow_control = match args.get("flowControl") {
        None => d.flow_control,
        Some(Value::String(s)) if s == "none" => FlowSetting::None,
        Some(Value::String(s)) if s == "software" => FlowSetting::Software,
        Some(Value::String(s)) if s == "hardware" => FlowSetting::Hardware,
        _ => return Err(INVALID),
    };
    if !(300..=4_000_000).contains(&baud_rate)
        || !(5..=8).contains(&data_bits)
        || !matches!(stop_bits, 1..=2)
        || !(20..=2000).contains(&timeout_ms)
    {
        return Err(INVALID);
    }
    Ok(Settings {
        baud_rate,
        data_bits,
        stop_bits,
        timeout_ms,
        parity,
        flow_control,
    })
}

pub fn call(
    sessions: &mut Sessions,
    cfg: &Value,
    args: &Map<String, Value>,
) -> Result<Value, &'static str> {
    if !enabled(cfg) {
        return Err(DENIED);
    }
    match text(args, "action")? {
        "list" => {
            only(args, &["action"])?;
            Ok(json!({"ok":true,"ports":relai_serial::list_ports().map_err(Fault::code)?}))
        }
        "open" => {
            only(
                args,
                &[
                    "action",
                    "port",
                    "baudRate",
                    "dataBits",
                    "stopBits",
                    "parity",
                    "flowControl",
                    "timeoutMs",
                ],
            )?;
            let port = text(args, "port")?;
            if !cfg["deviceAccess"]["serial"]["approvedPorts"]
                .as_array()
                .is_some_and(|ports| ports.iter().any(|p| p.as_str() == Some(port)))
            {
                return Err(DENIED);
            }
            let grant = PortGrant::approved(
                PRINCIPAL,
                port,
                None,
                cfg["deviceAccess"]["serial"]["allowWrite"] == true,
            )
            .map_err(Fault::code)?;
            Ok(
                json!({"ok":true,"session":sessions.open(grant,settings(args)?).map_err(Fault::code)?}),
            )
        }
        "read" => {
            only(args, &["action", "sessionId", "maxBytes"])?;
            let limit = usize::try_from(number(args, "maxBytes", 4096)?).map_err(|_| INVALID)?;
            if !(1..=65536).contains(&limit) {
                return Err(INVALID);
            }
            let bytes = sessions
                .read(text(args, "sessionId")?, PRINCIPAL, limit)
                .map_err(Fault::code)?;
            Ok(json!({"ok":true,"bytesRead":bytes.len(),"dataBase64":STANDARD.encode(bytes)}))
        }
        "write" => {
            only(args, &["action", "sessionId", "dataBase64"])?;
            if cfg["deviceAccess"]["serial"]["allowWrite"] != true {
                return Err(DENIED);
            }
            let encoded = text(args, "dataBase64")?;
            if encoded.len() > 87384 {
                return Err(INVALID);
            }
            let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
            if bytes.is_empty() || bytes.len() > 65536 {
                return Err(INVALID);
            }
            Ok(
                json!({"ok":true,"bytesWritten":sessions.write(text(args,"sessionId")?,PRINCIPAL,&bytes)
                .map_err(Fault::code)?}),
            )
        }
        "status" => {
            only(args, &["action", "sessionId"])?;
            Ok(
                json!({"ok":true,"session":sessions.status(text(args,"sessionId")?,PRINCIPAL)
                .map_err(Fault::code)?}),
            )
        }
        "close" => {
            only(args, &["action", "sessionId"])?;
            sessions
                .close(text(args, "sessionId")?, PRINCIPAL)
                .map_err(Fault::code)?;
            Ok(json!({"ok":true,"closed":true}))
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_and_exact_port_are_required() {
        let mut manager = Sessions::new();
        let off = json!({"workspaces":{},"deviceAccess":{"serial":{"enabled":false}}});
        let list = json!({"action":"list"});
        assert_eq!(
            call(&mut manager, &off, list.as_object().unwrap()),
            Err(DENIED)
        );
        let on =
            json!({"workspaces":{},"deviceAccess":{"serial":{"enabled":true,"approvedPorts":[]}}});
        let open = json!({"action":"open","port":"COM3"});
        assert_eq!(
            call(&mut manager, &on, open.as_object().unwrap()),
            Err(DENIED)
        );
    }
    #[test]
    fn actions_reject_unexpected_keys_and_unapproved_writes() {
        let mut manager = Sessions::new();
        let cfg = json!({"deviceAccess":{"serial":{"enabled":true,"approvedPorts":["COM3"],"allowWrite":false}}});
        let list = json!({"action":"list","port":"COM3"});
        assert_eq!(
            call(&mut manager, &cfg, list.as_object().unwrap()),
            Err(INVALID)
        );
        let write = json!({"action":"write","sessionId":"ser_fake","dataBase64":"eA=="});
        assert_eq!(
            call(&mut manager, &cfg, write.as_object().unwrap()),
            Err(DENIED)
        );
        let bad = json!({"action":"open","port":"COM3","baudRate":0});
        assert_eq!(
            call(&mut manager, &cfg, bad.as_object().unwrap()),
            Err(INVALID)
        );
    }
}
