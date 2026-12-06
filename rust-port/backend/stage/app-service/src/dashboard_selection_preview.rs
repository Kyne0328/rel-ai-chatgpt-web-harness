//! Inert dashboard session-selection plan for fixed synthetic metadata.
//! No URL input, bootstrap tokens, IO, browser, window, or route execution.
use crate::config::trim;
use serde_json::{Value, json};

const FIXTURE: &str = "relai-synthetic-dashboard-selection-v1";
const ROUTES: [&str; 10] = [
    "",
    "home",
    "tasks",
    "workspaces",
    "diagnostics",
    "settings/connection",
    "settings/application",
    "tasks?workspace=SampleDocs&task=fixture-task-a",
    "tasks?workspace=SampleLibrary&task=fixture-task-b",
    "workspaces?workspace=SampleDocs&focus=1",
];
fn keys(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.keys().all(|k| allowed.contains(&k.as_str())))
}
fn route(value: Option<&Value>) -> Result<&'static str, &'static str> {
    let Some(raw) = value else {
        return Ok("");
    };
    let raw = raw.as_str().ok_or("invalid_fixture_route")?;
    let trimmed = trim(raw);
    let text = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !raw.is_empty() && text.is_empty() {
        return Err("invalid_fixture_route");
    }
    ROUTES
        .iter()
        .copied()
        .find(|r| *r == text)
        .ok_or("invalid_fixture_route")
}
fn flag(value: &Value, name: &str) -> Result<bool, &'static str> {
    match value.get(name) {
        None => Ok(false),
        Some(v) => v.as_bool().ok_or("invalid_fixture_flag"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    endpoint: &'static str,
    generation: Option<u64>,
}
fn endpoint(value: &Value) -> Result<&'static str, &'static str> {
    match value.as_str() {
        Some("fixture-a") => Ok("fixture-a"),
        Some("fixture-b") => Ok("fixture-b"),
        _ => Err("invalid_fixture_endpoint"),
    }
}
fn identity(value: &Value) -> Result<Identity, &'static str> {
    let generation = match value.get("authGeneration") {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|n| *n > 0 && *n <= 1_000_000)
                .ok_or("invalid_fixture_generation")?,
        ),
    };
    Ok(Identity {
        endpoint: endpoint(&value["endpoint"])?,
        generation,
    })
}
fn live(value: &Value) -> Result<Option<Identity>, &'static str> {
    if value.is_null() {
        return Ok(None);
    }
    if !keys(value, &["endpoint", "authGeneration"]) {
        return Err("invalid_fixture_identity");
    }
    let id = identity(value)?;
    if id.generation.is_none() {
        return Err("missing_fixture_generation");
    }
    Ok(Some(id))
}
struct Document {
    id: Identity,
    route: &'static str,
    ready: bool,
    crashed: bool,
    visible: bool,
}
struct Proof {
    before: Option<Identity>,
    after: Option<Identity>,
    document_endpoint: Option<&'static str>,
    checked_revision: u64,
    reveal_revision: u64,
    ready: bool,
    navigation: &'static str,
}
impl Proof {
    fn read(value: &Value) -> Result<Self, &'static str> {
        if !keys(
            value,
            &[
                "liveBefore",
                "liveAfter",
                "documentEndpoint",
                "checkedRevision",
                "revealRevision",
                "ready",
                "navigation",
            ],
        ) {
            return Err("invalid_fixture_proof");
        }
        let navigation = match value.get("navigation") {
            None => "ok",
            Some(v) if v == "ok" => "ok",
            Some(v) if v == "aborted" => "aborted",
            Some(v) if v == "failed" => "failed",
            _ => return Err("invalid_navigation_receipt"),
        };
        let revision = |key: &str| {
            value[key]
                .as_u64()
                .filter(|v| *v <= 1_000_000)
                .ok_or("invalid_document_revision")
        };
        Ok(Self {
            before: live(&value["liveBefore"])?,
            after: live(&value["liveAfter"])?,
            document_endpoint: if value["documentEndpoint"].is_null() {
                None
            } else {
                Some(endpoint(&value["documentEndpoint"])?)
            },
            checked_revision: revision("checkedRevision")?,
            reveal_revision: revision("revealRevision")?,
            ready: value["ready"]
                .as_bool()
                .ok_or("missing_fixture_ready_proof")?,
            navigation,
        })
    }
}
struct Plan {
    dispatch: &'static str,
    transition: &'static str,
    result: &'static str,
    reason: &'static str,
    route: &'static str,
    discarded_hidden: bool,
}
impl Plan {
    fn initial(dispatch: &'static str) -> Self {
        Self {
            dispatch,
            transition: "none",
            result: "hold",
            reason: "",
            route: "",
            discarded_hidden: false,
        }
    }
    fn dto(&self) -> Value {
        json!({"syntheticFixture":true,"evaluationOnly":true,"browserOpened":false,
            "dispatch":self.dispatch,"transition":self.transition,"result":self.result,"reason":self.reason,
            "fixtureRoute":self.route,"discardedHiddenDocument":self.discarded_hidden})
    }
}

pub fn plan(input: &Value) -> Result<Value, &'static str> {
    if !keys(
        input,
        &[
            "fixture",
            "request",
            "pending",
            "quitting",
            "reloadRequired",
            "current",
            "target",
            "proof",
        ],
    ) || input["fixture"] != FIXTURE
    {
        return Err("synthetic_dashboard_fixture_required");
    }
    let request = &input["request"];
    if !keys(request, &["route", "forceReload"]) {
        return Err("invalid_open_request");
    }
    let asked = route(request.get("route"))?;
    let forced = flag(request, "forceReload")?;
    let reload = flag(input, "reloadRequired")? || forced;
    let pending = match input.get("pending") {
        None => "none",
        Some(v) if v == "none" => "none",
        Some(v) if v == "settles" => "settles",
        Some(v) if v == "fails" => "fails",
        _ => return Err("invalid_pending_fixture_state"),
    };
    let current = if input["current"].is_null() {
        None
    } else {
        let current = &input["current"];
        if !keys(
            current,
            &[
                "endpoint",
                "authGeneration",
                "route",
                "readyDocument",
                "crashed",
                "visible",
            ],
        ) {
            return Err("invalid_current_fixture_document");
        }
        Some(Document {
            id: identity(current)?,
            route: route(current.get("route"))?,
            ready: flag(current, "readyDocument")?,
            crashed: flag(current, "crashed")?,
            visible: flag(current, "visible")?,
        })
    };
    let target = &input["target"];
    if !keys(target, &["endpoint", "authGeneration", "route"]) {
        return Err("invalid_target_fixture_document");
    }
    let target_identity = identity(target)?;
    let target_route = route(target.get("route"))?;
    let proof = Proof::read(&input["proof"])?;
    let mut out = Plan::initial("direct");
    if flag(input, "quitting")? {
        out.reason = "desktop_quitting";
        return Ok(out.dto());
    }
    if asked.is_empty() && !forced {
        if pending != "none" {
            out.dispatch = "join_pending";
            out.result = "joins_existing_open";
            return Ok(out.dto());
        }
        if let Some(doc) = &current
            && doc.ready
            && !doc.crashed
            && doc.id.generation.is_some()
            && proof.before == Some(doc.id)
        {
            out.transition = "warm_reveal";
            out.result = "reveal";
            out.route = doc.route;
            return Ok(out.dto());
        }
    }
    if pending != "none" {
        out.dispatch = "queue_explicit_after_pending";
        if pending == "fails" {
            out.reason = "pending_open_failed";
            return Ok(out.dto());
        }
    }
    let same = current
        .as_ref()
        .is_some_and(|d| d.id.endpoint == target_identity.endpoint);
    let auth_refresh = same
        && current.as_ref().is_some_and(|d| {
            target_identity.generation.is_some()
                && d.id.generation.is_some()
                && d.id.generation != target_identity.generation
        });
    let old_route = current.as_ref().map_or("", |d| d.route);
    let hidden = !current.as_ref().is_some_and(|d| d.visible);
    let reload_document = !same || auth_refresh || reload;
    let hash_only = !reload_document && !asked.is_empty() && asked != old_route;
    out.transition = if reload_document {
        "full_reload"
    } else if hash_only {
        "hash_only"
    } else {
        "unchanged"
    };
    out.route = if !asked.is_empty() {
        asked
    } else if !reload_document || (reload || auth_refresh) && !old_route.is_empty() {
        old_route
    } else {
        target_route
    };
    if (reload_document && proof.navigation == "failed") || (hash_only && proof.navigation != "ok")
    {
        out.reason = "navigation_failed";
        out.discarded_hidden = hidden;
    } else if hidden && !proof.ready {
        out.reason = "document_not_ready";
        out.discarded_hidden = proof.checked_revision == proof.reveal_revision;
    } else if proof.after != Some(target_identity) {
        out.reason = "stale_connection_identity";
    } else if hidden && proof.checked_revision != proof.reveal_revision {
        out.reason = "stale_document_revision";
    } else if proof.document_endpoint != Some(target_identity.endpoint) {
        out.reason = "document_endpoint_changed";
    } else {
        out.result = "reveal";
    }
    Ok(out.dto())
}
