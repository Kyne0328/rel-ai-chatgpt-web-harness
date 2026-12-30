//! One month of local aggregate counts from the currently supervised service.
//! No event records, dimension values, or settings cross the bridge.
use super::{Checked, Dashboard, Invalid, Route, ServiceSupervisor, Unavailable, read_saved_auth};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MonthlyAnalytics {
    month: String,
    tool_calls: u64,
    successes: u64,
    failures: u64,
    recoverable_failures: u64,
    infrastructure_failures: u64,
    execution_ms: u64,
}

pub(super) fn valid_month(month: &str) -> bool {
    let b = month.as_bytes();
    b.len() == 7
        && b[..4].iter().all(u8::is_ascii_digit)
        && &b[..4] != b"0000"
        && b[4] == b'-'
        && b[5..].iter().all(u8::is_ascii_digit)
        && (1..=12).contains(&((b[5] - b'0') * 10 + (b[6] - b'0')))
}

fn project(month: &str, reply: &Value) -> Checked<MonthlyAnalytics> {
    let value: MonthlyAnalytics =
        serde_json::from_value(reply["analytics"].clone()).map_err(|_| Unavailable)?;
    const MAX: u64 = (1 << 53) - 1;
    if value.month != month
        || value.successes.checked_add(value.failures) != Some(value.tool_calls)
        || [
            value.tool_calls,
            value.recoverable_failures,
            value.infrastructure_failures,
            value.execution_ms,
        ]
        .iter()
        .any(|v| *v > MAX)
    {
        return Err(Unavailable);
    }
    Ok(value)
}

impl ServiceSupervisor {
    pub fn monthly_analytics(&mut self, state: &Path, month: &str) -> Checked<MonthlyAnalytics> {
        if !valid_month(month) {
            return Err(Invalid);
        }
        let token = read_saved_auth(state).map_err(|_| Unavailable)?;
        let session = Dashboard::login(self, state)?;
        let (_, reply) = session
            .owner
            .exchange(self, Route::Analytics(&session.cookie, &token, month))?;
        let result = project(month, &reply)?;
        if read_saved_auth(state).map_err(|_| Unavailable)? != token {
            return Err(Unavailable);
        }
        session.reauthorize(self, state)?;
        session.owner.check(self)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fixed_month_route_needs_both_cookie_and_bearer() {
        let query = Route::Analytics("fixture-cookie", "fixture-bearer", "2026-09")
            .encode(4321)
            .unwrap();
        assert!(query.starts_with("GET /api/native/monthly-analytics?month=2026-09 HTTP/1.1\r\n"));
        assert!(query.contains("\r\nCookie: relai_dashboard_session=fixture-cookie\r\n"));
        assert!(query.contains("\r\nAuthorization: Bearer fixture-bearer\r\n"));
        for bad in [
            "",
            "0000-01",
            "2026-00",
            "2026-13",
            "2026-01\r\n",
            "2026-01&a=1",
        ] {
            assert!(
                Route::Analytics("cookie", "bearer", bad)
                    .encode(4321)
                    .is_err()
            );
        }
    }

    #[test]
    fn projection_fails_closed_on_unknown_forged_or_unsafe_totals() {
        let data = json!({"analytics": {"month":"2026-08","toolCalls":2,"successes":1,"failures":1,
                           "recoverableFailures":0,"infrastructureFailures":0,"executionMs":43}});
        assert_eq!(project("2026-08", &data).unwrap().tool_calls, 2);
        assert!(project("2026-09", &data).is_err());
        let mut extra = data.clone();
        extra["analytics"]["private"] = json!("sentinel");
        assert!(project("2026-08", &extra).is_err());
        let mut forged = data.clone();
        forged["analytics"]["toolCalls"] = json!(9);
        assert!(project("2026-08", &forged).is_err());
        let mut huge = data;
        huge["analytics"]["executionMs"] = json!(1_u64 << 53);
        assert!(project("2026-08", &huge).is_err());
    }
}
