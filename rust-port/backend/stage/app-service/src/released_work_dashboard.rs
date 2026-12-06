//! Read-only Dashboard capability for the exact selected local HTTP Work.
//! The router, not this module, must enforce the normal Dashboard cookie.
use super::{LoopbackWork, Pinned, Result, WorkFault, admitted, fingerprint};
use crate::release_work::{
    Fault, OwnedPlanEventSnapshot, Scope, dashboard_projection, read_owned_plan_events,
    read_owned_terminal_events,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;

const MAX_QUERY: usize = 16_384;
const STOCK_PAGE_SIZE: usize = 200;

#[derive(Clone, Copy)]
enum ActivityPhase {
    Planning,
    ConfirmedTerminal,
}

/// The writer has already verified the exact transaction/attachment and
/// maintained index. Keep the two distinct stock presentation shapes apart
/// here: terminal tool names are strings, never a Plan-style invocation.
fn terminal_page_matches(session: &Value, snapshot: &OwnedPlanEventSnapshot) -> bool {
    let (tool, actions, event_type, label) = match session["status"].as_str() {
        Some("completed") if session["state"] == "ended"
            && session["endReason"] == "explicit_completion" && session["completionKnown"] == true =>
        {
            ("work.finish", &["finish", "complete"][..], "task.completion.committed", "Task completed")
        }
        Some("cancelled") if session["state"] == "ended"
            && session["endReason"] == "explicit_cancellation" && session["completionKnown"] == false =>
        {
            ("work.cancel", &["cancel"][..], "task.cancellation.committed", "Cancel work session")
        }
        _ => return false,
    };
    let Some(task) = session["id"].as_str() else { return false; };
    if snapshot.entries.len() < 2 {
        return false;
    }
    let mut terminals = 0;
    let mut plans = 0;
    for entry in &snapshot.entries {
        let e = &entry.wire;
        if e["taskId"] != task || e["sessionId"] != task || e["workspace"] != ""
            || e["timestamp"] != entry.event_timestamp
        {
            return false;
        }
        if e["action"] == "work.plan" {
            plans += 1;
            continue;
        }
        if e["action"] == "work.context" {
            // The same selected fence and checked index already proved the
            // complete typed planning event. Context is not a terminal event
            // and does not remove the existing changed Plan prerequisite.
            continue;
        }
        if !e["action"].as_str().is_some_and(|action| actions.contains(&action))
            || e["tool"] != tool || e["eventType"] != event_type || e["title"] != label
            || e["metadata"]["internalOperation"] != tool
            || e["status"] != "succeeded" || e["ok"] != true || e["category"] != "tool"
            || !e["eventId"].as_str().is_some_and(|id| !id.is_empty() && e["operationId"] == id)
            || !e["summary"].as_str().is_some_and(|note| !note.is_empty() && note.encode_utf16().count() <= 500)
            || e.get("completedAt").is_some() || e.get("durationMs").is_some() || e.get("invocationId").is_some()
        {
            return false;
        }
        terminals += 1;
    }
    plans > 0 && terminals == 1
}

fn selected_activity_reply(snapshot: OwnedPlanEventSnapshot, activity_only: bool, phase: ActivityPhase) -> Result<Value> {
    match phase {
        ActivityPhase::Planning if snapshot.session["status"] == "planning" => (),
        ActivityPhase::ConfirmedTerminal if terminal_page_matches(&snapshot.session, &snapshot) => (),
        _ => return Err(Fault::WorkUnavailable.into()),
    }
    let OwnedPlanEventSnapshot { task_updated_at_ms, entries, mut session } = snapshot;
    let total_count = entries.len();
    let task = session["id"].as_str().ok_or(Fault::WorkUnavailable)?;
    if !(1..=STOCK_PAGE_SIZE).contains(&total_count) || task_updated_at_ms <= 0
    {
        return Err(Fault::WorkUnavailable.into());
    }
    let cursor = entries.last().ok_or(Fault::WorkUnavailable)?;
    let page = json!({
        "hasMore": false, "totalCount": total_count,
        "nextCursor": {"eventTimestamp": cursor.event_timestamp, "taskUpdatedAtMs": task_updated_at_ms,
                       "taskId": task, "eventIndex": cursor.event_index}
    });
    let entries: Vec<_> = entries.into_iter().map(|entry| entry.wire).collect();
    if activity_only {
        Ok(json!({"ok":true,"activity":{"entries":entries,"page":page}}))
    } else {
        // For an off-page task, the stock inspector requires the independent
        // selected session. Never attach the diagnostic/audit trace.
        session["events"] = json!(entries);
        Ok(json!({"ok":true,"session":session,"activity":page}))
    }
}

#[derive(Clone)]
pub struct DashboardWorkReader {
    copy: Arc<Mutex<Pinned>>,
}

impl LoopbackWork {
    /// Trusted startup can mount a separate GET-only capability without
    /// passing the actor bearer, a tool dispatcher, or any path to Dashboard.
    pub fn dashboard_reader(&self) -> Result<DashboardWorkReader> {
        let state = admitted(&self.copy)?;
        if !state
            .http
            .as_ref()
            .is_some_and(|grant| bool::from(grant.digest.ct_eq(&self.expected)))
        {
            return Err(WorkFault::Unauthorized);
        }
        Ok(DashboardWorkReader {
            copy: Arc::clone(&self.copy),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Detail {
    Full,
    Activity,
    Unsupported,
    Invalid,
}

fn query(raw: &str) -> std::result::Result<(Cow<'_, str>, Detail), &'static str> {
    if raw.len() > MAX_QUERY {
        return Err("History query is too large.");
    }
    let mut selected = None;
    let mut activity = 0;
    let mut limit = 0;
    let mut cursor = 0;
    let mut trace = 0;
    let mut selected_activity = false;
    let mut extra = false;
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "task" => {
                if selected.replace(value).is_some() {
                    return Err("Exactly one task is required.");
                }
            }
            "activityOnly" => {
                activity += 1;
                selected_activity |= value == "1";
            }
            "activityLimit" => {
                limit += 1;
            }
            "activityCursor" => {
                cursor += 1;
            }
            "trace" => {
                trace += 1;
            }
            _ => extra = true,
        }
    }
    let selected = selected.ok_or("task is required.")?;
    if selected.trim().is_empty() {
        return Err("task is required.");
    }
    let detail = if extra || [activity, limit, cursor, trace].into_iter().any(|n| n > 1) {
        Detail::Invalid
    } else if limit + cursor + trace != 0 {
        Detail::Unsupported
    } else if selected_activity {
        Detail::Activity
    } else {
        Detail::Full
    };
    Ok((selected, detail))
}

fn error(code: u16, message: &str) -> (u16, Value) {
    (code, json!({"ok": false,"error": message}))
}

impl DashboardWorkReader {
    /// Only the cookie-authorized existing /api/tasks/files GET may ask
    /// about the same previously selected owner-held Work. This capability
    /// never returns a project, filename, diff, or repository authorization.
    pub fn projectless_changes(&self, query: Option<&str>) -> Option<(u16, Value)> {
        let raw = query.filter(|raw| raw.len() <= 1024)?;
        let mut args = url::form_urlencoded::parse(raw.as_bytes());
        let (name, requested) = args.next()?;
        if name != "task" || requested.trim().is_empty() {
            return None;
        }
        let mut state = match self.copy.lock() {
            Ok(state) => state,
            Err(_) => return Some(error(503, "The selected Changes record is unavailable.")),
        };
        let id = state.http.as_ref()?.work.as_deref()?;
        if requested.trim() != id {
            return None;
        }
        if args.next().is_some() {
            return Some(error(400, "The Changes files request is invalid."));
        }
        let scope = Scope::projectless(&fingerprint(super::HTTP_IDENTITY), id);
        let proved: Result<()> = (|| {
            state.verify()?;
            dashboard_projection::verify_projectless_changes(&mut state.db, &scope?)?;
            state.verify()
        })();
        Some(match proved {
            Ok(()) => error(400, "The saved task has no project identity. Reopen it from its original project to review changes."),
            Err(_) => error(503, "The selected Changes record is unavailable."),
        })
    }

    /// Call only for the existing /api/tasks/session GET after cookie auth.
    /// `None` means no matching live selection: only an independently
    /// configured closed History source may then answer. A matched row that
    /// cannot be safely read never falls through, even after copy replacement.
    pub fn get(&self, raw_query: Option<&str>) -> Option<(u16, Value)> {
        let (requested, detail) = match query(raw_query.unwrap_or_default()) {
            Ok(query) => query,
            Err(msg) => return Some(error(400, msg)),
        };
        // Inspect only the selection from trusted startup before checking the
        // backing store. A foreign ID never touches the attached SQLite file.
        let mut state = match self.copy.lock() {
            Ok(state) => state,
            Err(_) => return Some(error(503, "Work session details are unavailable.")),
        };
        let id = state.http.as_ref()?.work.as_deref()?;
        if requested.trim() != id {
            return None;
        }
        match detail {
            Detail::Invalid => return Some(error(400, "Invalid Work session query.")),
            Detail::Unsupported => {
                return Some(error(501, "Work activity and trace are unavailable."));
            }
            Detail::Full | Detail::Activity => (),
        }
        let activity_only = detail == Detail::Activity;
        let scope = Scope::projectless(&fingerprint(super::HTTP_IDENTITY), id);
        let attachment = &state.http.as_ref()?.attachment;
        let phase = match (
            attachment.plan_events.as_ref().is_some_and(|fence| fence.has_visible_events()),
            attachment.terminal_events.is_some(),
        ) {
            (true, false) => Some(ActivityPhase::Planning),
            (false, true) => Some(ActivityPhase::ConfirmedTerminal),
            (false, false) => None,
            // The confirmed close and the active lane are exclusive. Do not
            // let inconsistent proof state become another source or fallback.
            (true, true) => return Some(error(503, "Work session details are unavailable.")),
        };
        if activity_only && phase.is_none() {
            return Some(error(501, "Work activity and trace are unavailable."));
        }
        let view: Result<Value> = (|| {
            state.verify()?;
            let scope = scope?;
            let body = if let Some(phase) = phase {
                let Pinned { db, http, .. } = &mut *state;
                let attachment = &http.as_ref().ok_or(WorkFault::WorkUnavailable)?.attachment;
                let snapshot = match phase {
                    ActivityPhase::Planning => {
                        let fence = attachment.plan_events.as_ref().ok_or(WorkFault::WorkUnavailable)?;
                        read_owned_plan_events(db, &scope, fence)?
                    }
                    ActivityPhase::ConfirmedTerminal => {
                        let fence = attachment.terminal_events.as_ref().ok_or(WorkFault::WorkUnavailable)?;
                        read_owned_terminal_events(db, &scope, fence)?
                    }
                };
                selected_activity_reply(snapshot, activity_only, phase)?
            } else {
                let session = dashboard_projection::selected(&mut state.db, &scope)?;
                json!({"ok": true, "session": session})
            };
            state.verify()?;
            Ok(body)
        })();
        Some(match view {
            Ok(body) => (200, body),
            Err(WorkFault::WorkUnavailable | WorkFault::Domain(Fault::WorkUnavailable)) => {
                error(404, "Work session not found.")
            }
            Err(_) => error(503, "Work session details are unavailable."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_scalar_bounded_and_uses_existing_form_encoding() {
        assert_eq!(query(""), Err("task is required."));
        assert_eq!(query("task=%20%09"), Err("task is required."));
        assert_eq!(
            query("task=same&%74ask=other"),
            Err("Exactly one task is required.")
        );
        assert_eq!(
            query(&"a".repeat(MAX_QUERY + 1)),
            Err("History query is too large.")
        );
        assert_eq!(
            query("task=+work%2Did+"),
            Ok((Cow::Owned(" work-id ".into()), Detail::Full))
        );
        assert_eq!(
            query("task=work&activityOnly=1").unwrap().1,
            Detail::Activity
        );
        assert_eq!(
            query("task=work&activityCursor=%7B%7D").unwrap().1,
            Detail::Unsupported
        );
        assert_eq!(query("task=work&trace=1").unwrap().1, Detail::Unsupported);
        assert_eq!(query("task=work&activityOnly=1&activityLimit=200&activityCursor=%7B%7D").unwrap().1,
            Detail::Unsupported); // no retained page beyond this bounded live row
        assert_eq!(query("task=work&activityOnly=1&activityOnly=0").unwrap().1, Detail::Invalid);
        assert_eq!(query("task=work&activityOnly=1&activityWorkspace=other").unwrap().1, Detail::Invalid);
        assert_eq!(query("task=work&activityOnly=0").unwrap().1, Detail::Full);
        assert_eq!(query("task=work&owner=foreign").unwrap().1, Detail::Invalid);
    }

    #[test]
    #[ignore = "requires an explicit closed release copy and pinned oracle from replay-release-work-dashboard.mjs"]
    fn copied_release_attachment_matches_selected_dashboard_details() {
        use super::super::{FILE, OwnedWorkCopy};
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
        let root = PathBuf::from(std::env::var_os("RELAI_WORK_DASHBOARD_TEST_DIR").unwrap());
        let source = root.join("source").join(FILE);
        let oracle: Value =
            serde_json::from_slice(&fs::read(root.join("oracle.json")).unwrap()).unwrap();
        let unavailable = oracle["unassigned"].as_str().unwrap();
        let source_before = fs::read(&source).unwrap();
        let bearer = "work-isolated-actor-bearer-abcdefghijklmnopqrstuvwxyz";
        for branch in ["finish", "cancel"] {
            let dest = root.join(format!("adapter-{branch}"));
            let copy = OwnedWorkCopy::create_from_closed(&source, &dest).unwrap();
            let actor = LoopbackWork::attach(&copy, bearer, None, None).unwrap();
            let reader = actor.dashboard_reader().unwrap();
            assert!(reader.get(Some(&format!("task={unavailable}"))).is_none());
            let args = &oracle["inputs"][branch];
            let begin = actor.call(bearer, &args[0]).unwrap();
            let id = begin["work_id"].as_str().unwrap();
            let query = format!("task={id}");
            let stamped = || fs::read(dest.join(FILE)).unwrap();
            for phase in 0..3 {
                if phase != 0 {
                    let mut arguments = args[phase].clone();
                    arguments["work_id"] = json!(id);
                    actor.call(bearer, &arguments).unwrap();
                }
                let before = stamped();
                let (status, body) = reader.get(Some(&query)).unwrap();
                assert_eq!(status, 200);
                assert_eq!(body["session"]["id"], id);
                assert_eq!(body["session"]["taskId"], id);
                assert_eq!(body["session"]["sessionId"], id);
                let retained: Value = {
                    let state = copy.0.lock().unwrap();
                    let raw: String = state
                        .db
                        .query_row("SELECT payload FROM task_history WHERE id=?", [id], |r| {
                            r.get(0)
                        })
                        .unwrap();
                    serde_json::from_str(&raw).unwrap()
                };
                let mut comparable = body["session"].as_object().unwrap().clone();
                for key in ["id", "taskId", "sessionId"] {
                    comparable.remove(key);
                }
                assert_eq!(
                    comparable.remove("createdAt"),
                    Some(retained["createdAt"].clone())
                );
                assert_eq!(
                    comparable.remove("endedAt"),
                    (!retained["endedAt"].is_null()).then(|| retained["endedAt"].clone())
                );
                assert_eq!(json!(comparable), oracle["expected"][branch][phase]);
                assert_eq!(reader.get(Some(&query)), Some((status, body)));
                assert_eq!(
                    reader
                        .get(Some(&format!("{query}&activityOnly=1")))
                        .unwrap()
                        .0,
                    501
                );
                assert_eq!(
                    reader
                        .get(Some(&format!("{query}&task={unavailable}")))
                        .unwrap()
                        .0,
                    400
                );
                assert_eq!(stamped(), before);
            }
            // The genuine terminal row, including the recorded times, may
            // be in a later startup's source. It is not newly enrolled.
            let restart_source_dir = root.join(format!("restart-source-{branch}"));
            fs::create_dir(&restart_source_dir).unwrap();
            fs::set_permissions(&restart_source_dir, fs::Permissions::from_mode(0o700)).unwrap();
            let restart_source = restart_source_dir.join(FILE);
            let before_capture = stamped();
            {
                let state = copy.0.lock().unwrap();
                state
                    .db
                    .execute("VACUUM INTO ?", [restart_source.to_str().unwrap()])
                    .unwrap();
            }
            fs::set_permissions(&restart_source, fs::Permissions::from_mode(0o600)).unwrap();
            let restart_copy = OwnedWorkCopy::create_from_closed(
                &restart_source,
                &root.join(format!("new-attachment-{branch}")),
            )
            .unwrap();
            let fresh = LoopbackWork::attach(
                &restart_copy,
                "unrelated-work-bearer-for-fresh-fixture-abcdefghijklmnopqrstuvwxyz",
                None,
                None,
            )
            .unwrap();
            assert!(
                fresh
                    .dashboard_reader()
                    .unwrap()
                    .get(Some(&query))
                    .is_none()
            );
            assert_eq!(stamped(), before_capture);
            // This deliberate corruption affects only the private copy under
            // the same application mutex. It must not query cold History.
            {
                let state = copy.0.lock().unwrap();
                state
                    .db
                    .execute(
                        "DELETE FROM state_meta WHERE key=?",
                        [format!("work_mode:{id}")],
                    )
                    .unwrap();
            }
            let damaged = stamped();
            assert_eq!(reader.get(Some(&query)).unwrap().0, 404);
            assert_eq!(stamped(), damaged);
            fs::rename(&dest, root.join(format!("replaced-{branch}"))).unwrap();
            fs::create_dir(&dest).unwrap();
            assert_eq!(reader.get(Some(&query)).unwrap().0, 503);
            assert!(reader.get(Some(&format!("task={unavailable}"))).is_none());
        }
        assert_eq!(fs::read(&source).unwrap(), source_before);
    }
}
