//! The existing dashboard GET reports saved permissions, not live sessions.
//! Only these six scalars cross IPC. Paths and allowlist entries remain
//! private; no scan, session action or settings change is requested.
use super::{Checked, Dashboard, Route, ServiceSupervisor, Unavailable};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

pub(super) const LIMIT: usize = 256 * 1024;

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DevicePolicy {
    serial_enabled: bool,
    allow_write: bool,
    approved_port_count: usize,
    ssh_enabled: bool,
    allow_input: bool,
    approved_host_count: usize,
}

impl ServiceSupervisor {
    pub fn device_policy(&mut self, state: &Path) -> Checked<DevicePolicy> {
        let session = Dashboard::login(self, state)?;
        let (_, body) = session
            .owner
            .exchange(self, Route::Devices(&session.cookie))?;
        let policy = project(&body)?;
        // Discard the result if the saved credential or the supervised
        // generation stopped matching this session while it was in flight.
        session.reauthorize(self, state)?;
        session.owner.check(self)?;
        Ok(policy)
    }
}

fn approved_count(entries: &Value, max_units: usize) -> Checked<usize> {
    // Match the owner schema's array and UTF-16 string bounds. Count entries,
    // not distinct or reachable hardware, and never echo any entry on error.
    let values = entries.as_array().ok_or(Unavailable)?;
    if values.len() > 32
        || !values.iter().all(|v| {
            v.as_str()
                .is_some_and(|entry| (1..=max_units).contains(&entry.encode_utf16().count()))
        })
    {
        return Err(Unavailable);
    }
    Ok(values.len())
}

fn project(body: &Value) -> Checked<DevicePolicy> {
    let serial = &body["deviceAccess"]["serial"];
    let ssh = &body["deviceAccess"]["ssh"];
    Ok(DevicePolicy {
        serial_enabled: serial["enabled"].as_bool().ok_or(Unavailable)?,
        allow_write: serial["allowWrite"].as_bool().ok_or(Unavailable)?,
        approved_port_count: approved_count(&serial["approvedPorts"], 260)?,
        ssh_enabled: ssh["enabled"].as_bool().ok_or(Unavailable)?,
        allow_input: ssh["allowInput"].as_bool().ok_or(Unavailable)?,
        approved_host_count: approved_count(&ssh["approvedHosts"], 253)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn devices_use_only_the_same_cookie_and_fixed_read_route() {
        let sid = "z".repeat(43);
        let route = Route::Devices(&sid);
        assert!(route.body().is_none());
        assert_eq!(
            route.encode(4321).unwrap(),
            format!(
                "GET /api/devices HTTP/1.1\r\nCookie: relai_dashboard_session={sid}\r\n\
                Host: 127.0.0.1:4321\r\nConnection: close\r\n\r\n"
            )
        );
        let wire = format!(
            "HTTP/1.1 200 OK\r\nSet-Cookie: relai_dashboard_session={sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200\r\n\
            Content-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}"
        );
        assert!(route.decode(wire.as_bytes(), Unavailable).is_ok());
        for bad in [
            wire.replace(&sid, &"x".repeat(43)),
            wire.replace("200 OK", "401 Unauthorized"),
            wire.replace("200 OK", "302 Found"),
            wire.replace("true", "null"),
        ] {
            assert!(route.decode(bad.as_bytes(), Unavailable).is_err());
        }
    }

    #[test]
    fn device_policy_never_exposes_allowlist_contents_or_defaults_missing_choices() {
        let body = json!({
            "ok": true, "generalWorkDirectory":"/private/general-work",
            "machineAccess":{"enabled":true},
            "deviceAccess":{
                "serial":{"enabled":false,"allowWrite":true,"approvedPorts":[]},
                "ssh":{"enabled":true,"allowInput":false,"approvedHosts":["fixture.invalid"],"executable":"/private/ssh"}
            }
        });
        assert_eq!(
            serde_json::to_value(project(&body).unwrap()).unwrap(),
            json!({"serialEnabled":false,"allowWrite":true,"approvedPortCount":0,
                "sshEnabled":true,"allowInput":false,"approvedHostCount":1})
        );
        for (kind, key, bad) in [
            ("ssh", "enabled", json!(null)),
            ("serial", "enabled", json!(0)),
            ("serial", "allowWrite", json!("false")),
            ("ssh", "allowInput", json!(null)),
            ("serial", "approvedPorts", json!([null])),
            ("serial", "approvedPorts", json!([""])),
            ("serial", "approvedPorts", json!(["😀".repeat(131)])),
            ("ssh", "approvedHosts", json!(["a".repeat(254)])),
            ("ssh", "approvedHosts", json!("private")),
            ("ssh", "approvedHosts", json!(vec!["a"; 33])),
        ] {
            let mut malformed = body.clone();
            malformed["deviceAccess"][kind][key] = bad;
            assert_eq!(project(&malformed), Err(Unavailable));
        }
        assert_eq!(project(&json!({"ok":true})), Err(Unavailable));
    }
}
