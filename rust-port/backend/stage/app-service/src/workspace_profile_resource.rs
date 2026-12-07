//! A positive fixed-manifest metadata projection for an already granted file set.
//! No root, manifest contents, command discovery, config lookup, or whole workspace facts.
#[path = "workspace_navigation_resource.rs"]
mod navigation;
pub(crate) use navigation::{Resource, catalog, read, resource_for_uri};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MANIFESTS: &[&str] = &[
    "package.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "bun.lockb",
    "pyproject.toml",
    "requirements.txt",
    "poetry.lock",
    "Pipfile",
    "Cargo.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "gradlew",
    "composer.json",
    "Gemfile",
    ".csproj",
    "pubspec.yaml",
];

// Callers still check their held exact file grant and ordinary path policy.
pub(crate) fn is_fixed_manifest(path: &str) -> bool {
    MANIFESTS.contains(&path)
}

pub(super) fn eligible_alias(alias: &str) -> bool {
    (1..=80).contains(&alias.len())
        && alias == alias.trim()
        && !matches!(alias, "." | "..")
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
}

pub(crate) fn uri(alias: &str, paths: &BTreeSet<String>) -> Option<String> {
    (eligible_alias(alias) && MANIFESTS.iter().any(|name| paths.contains(*name)))
        .then(|| format!("relai://workspace/{}/profile", alias.replace(' ', "%20")))
}

pub(crate) fn tool(alias: &str, paths: &BTreeSet<String>) -> Option<Value> {
    Some(json!({
        "uri":uri(alias,paths)?,"name":format!("Workspace {alias} Profile"),
        "description":"Stack and package-manager hints from positively observed fixed manifest names in the explicit file grant. Not a full workspace inventory.",
        "mimeType":"application/json"
    }))
}

pub(crate) fn profile(
    alias: &str,
    paths: &BTreeSet<String>,
    requested: &str,
    mut observed: impl FnMut(&str) -> bool,
) -> Option<Value> {
    // Exact server-derived URI equality, not caller-provided alias/path resolution.
    if uri(alias, paths).as_deref() != Some(requested) {
        return None;
    }
    let payload = profile_payload(alias, paths, &mut observed)?;
    resource_body(requested, payload)
}

fn profile_payload(
    alias: &str,
    paths: &BTreeSet<String>,
    mut observed: impl FnMut(&str) -> bool,
) -> Option<Value> {
    let manifests = MANIFESTS
        .iter()
        .copied()
        .filter(|p| paths.contains(*p) && observed(p))
        .collect::<Vec<_>>();
    if manifests.is_empty() {
        return None;
    }
    let mut hints = Vec::new();
    let present = |name| manifests.contains(&name);
    if present("package.json") {
        hints.push("Node/JavaScript/TypeScript project");
    }
    if present("pnpm-lock.yaml") {
        hints.push("Likely package manager: pnpm");
    } else if present("yarn.lock") {
        hints.push("Likely package manager: yarn");
    } else if present("package-lock.json") {
        hints.push("Likely package manager: npm");
    }
    if present("pyproject.toml") || present("requirements.txt") {
        hints.push("Python project");
    }
    if present("Cargo.toml") {
        hints.push("Rust project");
    }
    if present("go.mod") {
        hints.push("Go project");
    }
    if present("pubspec.yaml") {
        hints.push("Flutter/Dart project");
    }
    Some(json!({
        "workspace":alias,"manifests":manifests,"hints":hints,
        "coverage":"explicitFixedManifestGrant",
        "completeWorkspaceProfile":false,
        "hintScope":"observedGrantedManifestNames",
        "notInspected":["workspaceTree","ungrantedFiles","manifestContents","commands","instructions"],
        "cache":{"ttlMs":0,"cacheScope":"private"}
    }))
}

fn resource_body(uri: &str, payload: Value) -> Option<Value> {
    let mut text = serde_json::to_string_pretty(&payload).ok()?;
    text.push('\n');
    let resource = json!({"contents":[{"uri":uri,"mimeType":"application/json","text":text}]});
    (serde_json::to_vec(&resource).ok()?.len() <= 256 * 1024).then_some(resource)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| (*s).into()).collect()
    }
    #[test]
    fn only_positive_fixed_grants_contribute_ordered_released_hints() {
        let grant = paths(&[
            "package.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "go.mod",
            "docs/Cargo.toml",
            "notes.txt",
            "private/.env",
        ]);
        let mut reads = vec![];
        let mut before = Vec::new();
        let record = tool("Local Notes", &grant).unwrap();
        assert_eq!(record["uri"], "relai://workspace/Local%20Notes/profile");
        let r = profile(
            "Local Notes",
            &grant,
            record["uri"].as_str().unwrap(),
            |p| {
                reads.push(p.to_owned());
                p != "pnpm-lock.yaml"
            },
        )
        .unwrap();
        before.extend(["package.json", "pnpm-lock.yaml", "yarn.lock", "go.mod"]);
        assert_eq!(reads, before);
        let b: Value = serde_json::from_str(r["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            b["manifests"],
            json!(["package.json", "yarn.lock", "go.mod"])
        );
        assert_eq!(
            b["hints"],
            json!([
                "Node/JavaScript/TypeScript project",
                "Likely package manager: yarn",
                "Go project"
            ])
        );
        assert_eq!(b["completeWorkspaceProfile"], false);
        for key in [
            "root",
            "manifestContents",
            "discoveredCommands",
            "projectInstructions",
        ] {
            assert!(b.get(key).is_none());
        }
    }
    #[test]
    fn additional_tagged_root_manifest_names_are_positive_metadata_only() {
        let grant = paths(&[
            "Gemfile",
            "composer.json",
            "pom.xml",
            "build.gradle",
            "Pipfile",
            "poetry.lock",
            "docs/package.json",
            ".env.synthetic",
        ]);
        let mut checked = Vec::new();
        let uri = uri("demo", &grant).unwrap();
        let reply = profile("demo", &grant, &uri, |path| {
            checked.push(path.to_owned());
            path != "Gemfile"
        })
        .unwrap();
        let body: Value =
            serde_json::from_str(reply["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            checked,
            ["poetry.lock", "Pipfile", "pom.xml", "build.gradle", "composer.json", "Gemfile"]
        );
        assert_eq!(
            body["manifests"],
            json!(["poetry.lock", "Pipfile", "pom.xml", "build.gradle", "composer.json"])
        );
        assert_eq!(body["hints"], json!([]));
        assert_eq!(body["completeWorkspaceProfile"], false);
        assert!(body.get("manifestContents").is_none());
        let singleton = paths(&["pom.xml"]);
        assert!(tool("demo", &singleton).is_some());
        let isolated = profile("demo", &singleton, &uri, |p| p == "pom.xml").unwrap();
        let isolated: Value =
            serde_json::from_str(isolated["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(isolated["manifests"], json!(["pom.xml"]));
        assert_eq!(isolated["hints"], json!([]));
        assert!(profile("demo", &singleton, &uri, |_| false).is_none());
        let nested = paths(&["docs/pom.xml"]);
        assert!(tool("demo", &nested).is_none());
        assert!(profile("demo", &nested, &uri, |_| panic!("nested manifest was observed")).is_none());
    }

    #[test]
    fn binary_lockfile_and_wrapper_are_exact_stat_only_names() {
        let cases = [
            ("bun.lockb", "nested/bun.lockb", "bun.lock"),
            ("gradlew", "nested/gradlew", "gradlew.bat"),
        ];
        for (root, nested, unsupported) in cases {
            let granted = paths(&[root, nested, unsupported, ".env"]);
            let uri = uri("demo", &granted).unwrap();
            let mut observed = Vec::new();
            let wire = profile("demo", &granted, &uri, |p| {
                observed.push(p.to_owned());
                true
            })
            .unwrap();
            let body: Value =
                serde_json::from_str(wire["contents"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(observed, [root]);
            assert_eq!(body["manifests"], json!([root]));
            assert_eq!(body["hints"], json!([]));
            assert!(body.get("manifestContents").is_none());
            assert!(profile("demo", &granted, &uri, |_| false).is_none());
        }
        assert!(uri("demo", &paths(&["nested/bun.lockb", "nested/gradlew"])).is_none());
    }

    #[test]
    fn csproj_is_the_literal_tagged_root_name_not_an_extension_match() {
        let grant = paths(&[".csproj", "Example.csproj", "nested/.csproj", ".env"]);
        let resource = uri("demo", &grant).unwrap();
        let mut seen = Vec::new();
        let wire = profile("demo", &grant, &resource, |p| {
            seen.push(p.to_owned());
            true
        })
        .unwrap();
        let body: Value =
            serde_json::from_str(wire["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(seen, [".csproj"]);
        assert_eq!(body["manifests"], json!([".csproj"]));
        assert_eq!(body["hints"], json!([]));
        assert!(body.get("manifestContents").is_none());
        assert!(uri("demo", &paths(&["Example.csproj", "nested/.csproj"])).is_none());
        assert!(profile("demo", &grant, &resource, |_| false).is_none());
    }

    #[test]
    fn foreign_uris_and_revoked_empty_observation_fail_closed() {
        let grant = paths(&["Cargo.toml"]);
        for uri in [
            "relai://workspace/foreign/profile",
            "relai://workspace/owned/profile/",
            "relai://workspace/%6fwned/profile",
        ] {
            assert!(profile("owned", &grant, uri, |_| panic!("not admitted")).is_none());
        }
        assert!(tool("../owned", &grant).is_none());
        assert!(tool("owned", &paths(&["nested/package.json"])).is_none());
        assert!(
            profile("owned", &grant, "relai://workspace/owned/profile", |_| {
                false
            })
            .is_none()
        );
    }
}
