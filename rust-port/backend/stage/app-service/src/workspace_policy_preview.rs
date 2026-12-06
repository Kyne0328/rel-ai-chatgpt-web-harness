//! Offline synthetic projection of the 1.3.0 client-grant utility.
//! This is not an authorization engine: no usable grant, credential or action
//! is returned and no runtime transport or admission path calls this module.
use crate::config::trim;
use serde_json::{Value, json};
use std::collections::HashSet;

const FIXTURE: &str = "relai-synthetic-client-policy-v1";
const CAPABILITIES: [&str; 6] = [
    "repository:read",
    "repository:write",
    "command:execute",
    "process:manage",
    "computer:control",
    "git:publish",
];

// Representative actual operation IDs, not public tool names. Anything not
// in this small decision-preview catalog is intentionally unclassified.
fn capability(op: &str) -> Option<&'static str> {
    match op {
        "read" | "search.text" | "process.read" => Some("repository:read"),
        "edit" => Some("repository:write"),
        "exec" => Some("command:execute"),
        "process.start" => Some("process:manage"),
        "computer" => Some("computer:control"),
        "publish.push" => Some("git:publish"),
        _ => None,
    }
}

fn workspace_alias(alias: &str) -> bool {
    (1..=80).contains(&alias.len())
        && !matches!(
            alias,
            "." | ".." | "__proto__" | "constructor" | "prototype"
        )
        && alias
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
}

fn supported_keys(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|name| keys.contains(&name.as_str())))
}

fn list(raw: &Value) -> Option<Vec<&str>> {
    let values = raw.as_array()?;
    if values.len() > 128 {
        return None;
    }
    let mut seen = HashSet::new();
    values
        .iter()
        .map(|v| v.as_str().map(trim))
        .collect::<Option<Vec<_>>>()
        .map(|list| {
            list.into_iter()
                .filter(|s| !s.is_empty() && seen.insert(*s))
                .collect()
        })
}

struct Policy<'a> {
    capabilities: Vec<&'a str>,
    workspaces: Vec<&'a str>,
}
fn client_policy(raw: &Value) -> Option<Policy<'_>> {
    if !supported_keys(raw, &["version", "kind", "capabilities", "workspaces"])
        || raw["kind"] != "client_grant"
    {
        return None;
    }
    let version = &raw["version"];
    if version.as_f64() != Some(1.0) && version.as_str().map(trim) != Some("1") {
        return None;
    }
    let capabilities = list(&raw["capabilities"])?
        .into_iter()
        .filter(|s| CAPABILITIES.contains(s))
        .collect::<Vec<_>>();
    let workspaces = list(&raw["workspaces"])?;
    if capabilities.is_empty()
        || workspaces.is_empty()
        || workspaces.iter().any(|a| *a != "*" && !workspace_alias(a))
    {
        return None;
    }
    Some(Policy {
        capabilities,
        workspaces,
    })
}

fn result(reason: &str, need: Option<&str>, visible: &[&str]) -> Value {
    json!({
        "synthetic":true, "evaluationOnly":true, "accessGranted":false,
        "ruleEligible":reason=="client_grant_matches_fixture",
        "reason":reason, "requiredCapability":need, "visibleFixtureWorkspaces":visible
    })
}

pub fn evaluate(input: &Value) -> Value {
    if input["fixture"] != FIXTURE
        || !supported_keys(
            input,
            &[
                "fixture",
                "profileEnabled",
                "principal",
                "operation",
                "workspace",
                "availableWorkspaces",
                "policy",
            ],
        )
    {
        return result("invalid_fixture", None, &[]);
    }
    if input["profileEnabled"] != true {
        return result("fixture_profile_disabled", None, &[]);
    }
    if input["principal"] != "client" {
        return result("authenticated_fixture_client_required", None, &[]);
    }
    let Some(policy) = client_policy(&input["policy"]) else {
        return result("invalid_client_grant", None, &[]);
    };
    let Some(available) =
        list(&input["availableWorkspaces"]).filter(|a| a.iter().all(|a| workspace_alias(a)))
    else {
        return result("invalid_fixture_workspace_list", None, &[]);
    };
    let wildcard = policy.workspaces.contains(&"*");
    let in_scope = |a: &str| wildcard || policy.workspaces.contains(&a);
    let visible = available
        .iter()
        .copied()
        .filter(|a| in_scope(a))
        .collect::<Vec<_>>();
    let Some(need) = input["operation"].as_str().and_then(capability) else {
        return result("unclassified_operation", None, &visible);
    };
    if !policy.capabilities.contains(&need) {
        return result("capability_not_in_client_grant", Some(need), &visible);
    }
    let scope = input["workspace"].as_str().map(trim).unwrap_or("");
    if scope.is_empty() {
        return result("explicit_fixture_workspace_required", Some(need), &visible);
    }
    if scope == "." {
        return result("ambiguous_fixture_workspace", Some(need), &visible);
    }
    if !workspace_alias(scope) {
        return result("invalid_fixture_workspace", Some(need), &visible);
    }
    // Check the client's workspace scope *before* disclosing whether that
    // alias is configured; out-of-scope actual and imagined aliases look alike.
    if !in_scope(scope) {
        return result("workspace_not_in_client_grant", Some(need), &visible);
    }
    if !available.contains(&scope) {
        return result("fixture_workspace_unavailable", Some(need), &visible);
    }
    result("client_grant_matches_fixture", Some(need), &visible)
}
