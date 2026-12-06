//! Stock V10 Setup entry: answer only about the Dashboard service furnishing
//! this authenticated local response, not an optional MCP route or a tunnel.
use super::{Dashboard, browse_bootstrap::ListenerEvidence, digest};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const INITIAL_COMMIT_BUDGET: Duration = Duration::from_millis(250);
static PENDING: Semaphore = Semaphore::const_new(4);

fn evidence(app: &Dashboard, nonce: &[u8; 32]) -> ListenerEvidence {
    let Ok(state) = app.session.lock() else {
        return ListenerEvidence::Absent;
    };
    let active = state.cookie.filter(|(current, _)| bool::from(current.ct_eq(nonce)));
    state.native_anchor.as_ref().map_or(ListenerEvidence::Absent, |owner| {
        owner.listener_evidence(Instant::now(), active)
    })
}

pub(super) async fn wait_for_initial_commit(app: &Dashboard, nonce: &[u8; 32]) {
    if evidence(app, nonce) != ListenerEvidence::AwaitingCommit {
        return;
    }
    let Ok(_permit) = PENDING.try_acquire() else { return; };
    let _ = tokio::time::timeout(INITIAL_COMMIT_BUDGET, async {
        while evidence(app, nonce) == ListenerEvidence::AwaitingCommit {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await;
}

/// The existing V10 response always remains available with its original
/// states. Only a matching independent current native owner may refine its
/// local-service row, after the ordinary snapshot was successfully built.
pub(super) async fn snapshot(app: &Dashboard, query: Option<&str>, cookie: &str) -> Value {
    let nonce = digest(cookie);
    wait_for_initial_commit(app, &nonce).await;
    let mut view = app.events.as_ref().expect("normal authorized V10").snapshot(query);
    if evidence(app, &nonce) == ListenerEvidence::Committed {
        project(&mut view);
    }
    view
}

fn project(view: &mut Value) {
    if view["ok"] != true || view["connectionState"]["localService"]["status"] != "stopped" {
        return;
    }
    let Some(before) = view["snapshot"]["revision"].as_str() else { return; };
    let mut digest = Sha256::new();
    digest.update(b"native-dashboard-listener:running\0");
    digest.update(before.as_bytes());
    let after = URL_SAFE_NO_PAD.encode(digest.finalize());
    view["connectionState"]["localService"]["status"] = json!("running");
    view["snapshot"]["revision"] = json!(after);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_only_local_status_and_its_revision() {
        let mut view = json!({
            "ok":true,"connectionState":{"localService":{"status":"stopped"},
            "publicEndpoint":{"status":"disabled"},"chatgptReadiness":{"status":"unavailable"}},
            "mcpConnection":{"status":"stopped","activityStatus":"stopped","currentActiveToolCount":0},
            "mcpAuthentication":{"configured":false},"snapshot":{"revision":"original"}
        });
        let old = view.clone();
        project(&mut view);
        assert_eq!(view["connectionState"]["localService"]["status"], "running");
        assert_ne!(view["snapshot"]["revision"], old["snapshot"]["revision"]);
        let projected = view.clone();
        // No unrelated revision recomputation or adjacent getter changes.
        project(&mut view);
        assert_eq!(view, projected);
        view["snapshot"]["revision"] = old["snapshot"]["revision"].clone();
        view["connectionState"]["localService"]["status"] = json!("stopped");
        assert_eq!(view, old);
        for mut rejected in [
            json!({"ok":false,"error":"Dashboard state unavailable."}),
            json!({"ok":true,"connectionState":{"localService":{"status":"failed"}},"snapshot":{"revision":"original"}}),
            json!({"ok":true,"connectionState":{"localService":{"status":"stopped"}}}),
        ] {
            let before = rejected.clone();
            project(&mut rejected);
            assert_eq!(rejected, before);
        }
    }
}
