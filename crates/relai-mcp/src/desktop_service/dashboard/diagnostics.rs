//! Change only the optional diagnostics preference. Reuse the authenticated
//! service writer, which also owns consent generations and the retry queue.
//! No endpoint, trace, local path, timestamp or usage policy crosses IPC.
use super::{
    Checked, Conflict, Dashboard, DashboardSave, Invalid, Route, Saved, ServiceSupervisor,
    Unavailable, Unconfirmed,
};
use serde_json::{Value, json};
use std::path::Path;

fn choice(reply: &Value) -> Checked<bool> {
    let settings = &reply["settings"];
    if settings["usageReportingRequired"] != true {
        return Err(Unavailable);
    }
    settings["diagnosticsEnabled"].as_bool().ok_or(Unavailable)
}

impl Dashboard {
    fn read_diagnostics(&self, service: &mut ServiceSupervisor) -> Checked<bool> {
        let (_, data) = self
            .owner
            .exchange(service, Route::Telemetry(&self.cookie, None))?;
        choice(&data)
    }
}

impl ServiceSupervisor {
    pub fn set_diagnostic_telemetry(
        &mut self,
        state: &Path,
        expected: bool,
        enabled: bool,
    ) -> DashboardSave {
        let mut save = || -> Checked<()> {
            if enabled == expected {
                return Err(Invalid);
            }
            let session = Dashboard::login(self, state)?;
            if session.read_diagnostics(self)? != expected {
                return Err(Conflict);
            }
            let payload = json!({
                "expectedDiagnosticsEnabled": expected,
                "diagnosticsEnabled": enabled,
            });
            session.reauthorize(self, state)?;
            let (_, reply) = session
                .owner
                .exchange(self, Route::Telemetry(&session.cookie, Some(&payload)))?;
            if choice(&reply) != Ok(enabled) || session.read_diagnostics(self) != Ok(enabled) {
                // The writer may have committed before a reply or readback
                // failed. No rollback, repeat submission, or inferred success.
                return Err(Unconfirmed);
            }
            Ok(())
        };
        save().map_or_else(|e| e, |_| Saved)
    }
}

#[cfg(test)]
#[test]
fn telemetry_uses_only_the_cookie_route_and_explicit_saved_choice() {
    let session = "s".repeat(43);
    let read = Route::Telemetry(&session, None);
    let payload = json!({"expectedDiagnosticsEnabled":true, "diagnosticsEnabled":false});
    let save = Route::Telemetry(&session, Some(&payload));
    assert!(read.body().is_none());
    assert_eq!(save.body(), Some(&payload));
    for (route, method) in [(read, "GET"), (save, "POST")] {
        let request = route.encode(3333).unwrap();
        assert!(request.starts_with(&format!("{method} /api/telemetry HTTP/1.1\r\nCookie: ")));
        assert!(!request.contains("Authorization:"));
        assert!(!request.contains("endpoint"));
        assert!(!request.contains("usageReporting"));
    }
    for invalid in [
        json!({}),
        json!({"diagnosticsEnabled": true}),
        json!({"usageReportingRequired": false, "diagnosticsEnabled": true}),
        json!({"usageReportingRequired": true, "diagnosticsEnabled": "true"}),
        json!({"usageReportingRequired": true, "diagnosticsActive": true}),
    ] {
        assert_eq!(choice(&json!({"settings": invalid})), Err(Unavailable));
    }
    assert_eq!(
        choice(&json!({"settings":{
            "usageReportingRequired":true,"diagnosticsEnabled":true,"diagnosticsActive":false
        }})),
        Ok(true)
    );
}

// Reuse the existing supervised CLI and disposable explicit profile. No
// provider, live telemetry endpoint or other owner's profile is involved.
#[cfg(all(test, unix))]
pub(super) fn exercise(owner: &mut ServiceSupervisor, state: &Path, config: &Path) {
    let read = || serde_json::from_slice::<Value>(&std::fs::read(config).unwrap()).unwrap();
    let baseline = read();
    assert_eq!(baseline["telemetry"]["endpoint"], "");
    assert_eq!(baseline["telemetry"]["diagnosticsEnabled"], false);
    assert_eq!(owner.set_diagnostic_telemetry(state, true, false), Conflict);
    assert_eq!(owner.set_diagnostic_telemetry(state, false, false), Invalid);
    assert_eq!(read(), baseline);
    for enabled in [true, false] {
        assert_eq!(
            owner.set_diagnostic_telemetry(state, !enabled, enabled),
            Saved
        );
        let mut expected = baseline.clone();
        expected["telemetry"]["diagnosticsEnabled"] = enabled.into();
        assert_eq!(read(), expected);
    }
}
