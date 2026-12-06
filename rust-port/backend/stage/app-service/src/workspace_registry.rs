//! Metadata-only released config-editor subset in a dedicated private fixture.
//! Does not grant access, read project files, run discovery, or delete folders.
use crate::{
    config,
    onboarding::{Slot, Store, bounded_json},
};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    fs::{self, DirBuilder},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const MARKER: &str = ".relai-workspace-registry-fixture.json";
const CFG: &str = "config.json";
const BACKUP: &str = "config.json.bak";
const LOCK: &str = ".rust-onboarding.lock";
const PROJECTS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

fn deny(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn marker() -> Value {
    json!({"format":1,"scope":"synthetic-metadata-only-workspace-registry"})
}
fn require_marker(store: &Store) -> io::Result<()> {
    if matches!(store.read_slot(MARKER)?,Slot::Valid(v,_) if v==marker()) {
        Ok(())
    } else {
        Err(deny("Not an initialized synthetic registry."))
    }
}
fn require_empty(store: &Store) -> io::Result<()> {
    for entry in fs::read_dir(&store.root)? {
        if entry?.file_name() != LOCK {
            return Err(deny(
                "Registry initialization requires an empty private fixture.",
            ));
        }
    }
    Ok(())
}
fn seed(store: &Store) -> io::Result<Value> {
    config::normalize(
        &json!({"stateDir":store.root,"telemetry":{"diagnosticsEnabled":false}}),
        &store.root,
        &store.root,
    )
    .map_err(io::Error::other)
}
fn make_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn alias(s: &str) -> io::Result<&str> {
    let s = config::trim(s);
    if s.is_empty()
        || s.len() > 80
        || matches!(
            s,
            "." | ".."
                | "__proto__"
                | "constructor"
                | "prototype"
                | "toString"
                | "toLocaleString"
                | "valueOf"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "__defineGetter__"
                | "__defineSetter__"
                | "__lookupGetter__"
                | "__lookupSetter__"
        )
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(deny("Invalid fixture workspace alias."));
    }
    Ok(s)
}

fn records(cfg: &mut Value) -> io::Result<&mut Map<String, Value>> {
    cfg.get_mut("workspaces")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| deny("Invalid fixture metadata."))
}
fn dir_is_private(path: &Path, uid: u32) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
        return Err(deny(
            "Expected an existing private, non-linked fixture directory.",
        ));
    }
    Ok(())
}

fn project_path(store: &Store, s: &str) -> io::Result<PathBuf> {
    let s = config::trim(s).trim_end_matches('/');
    let r = store.root.join("projects");
    // Only compare a fixed child name first. Do not inspect/canonicalize a supplied
    // path or any non-fixture ancestor, and do not follow even a fixture symlink.
    let p = Path::new(s);
    if p.parent() != Some(r.as_path())
        || !p
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|n| PROJECTS.contains(&n))
    {
        return Err(deny("Path is outside the generated fixture projects."));
    }
    let checked = r.join(
        p.file_name()
            .ok_or_else(|| deny("Missing fixture project name."))?,
    );
    if !p.as_os_str().eq(checked.as_os_str()) {
        return Err(deny("Expected an exact fixture project path."));
    }
    let uid = fs::symlink_metadata(&store.root)?.uid();
    dir_is_private(&r, uid)?;
    dir_is_private(&checked, uid)?;
    Ok(checked)
}

fn text(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}
fn first<'a>(a: Option<&'a Value>, b: Option<&'a Value>) -> Option<&'a Value> {
    a.filter(|v| !v.is_null()).or(b.filter(|v| !v.is_null()))
}
fn parse_list(input: Option<&Value>, backup: &[String]) -> io::Result<Vec<String>> {
    let list = match input.filter(|v| !v.is_null() && v.as_str() != Some("")) {
        None => return Ok(backup.to_vec()),
        Some(Value::Array(values)) => values.iter().map(config::string).collect::<Vec<_>>(),
        Some(Value::String(value)) => value.split([',', '\n']).map(str::to_owned).collect(),
        Some(_) => return Err(deny("Expected a list or comma-separated text.")),
    };
    if list.len() > 64 {
        return Err(deny("Fixture list is too long."));
    }
    list.iter()
        .map(|s| config::trim(s))
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.len() > 4096 || s.chars().any(char::is_control) {
                Err(deny("Invalid fixture list item."))
            } else {
                Ok(s.into())
            }
        })
        .collect()
}

fn entry_paths(store: &Store, entry: &Value) -> io::Result<Vec<PathBuf>> {
    let values = entry["sourcePaths"]
        .as_array()
        .ok_or_else(|| deny("Invalid stored source paths."))?;
    if values.is_empty() || values.len() > PROJECTS.len() {
        return Err(deny("Expected generated fixture projects."));
    }
    let result = values
        .iter()
        .map(|p| {
            project_path(
                store,
                p.as_str().ok_or_else(|| deny("Invalid stored path."))?,
            )
        })
        .collect::<io::Result<Vec<_>>>()?;
    if entry["path"].as_str() != result.first().and_then(|p| p.to_str()) {
        return Err(deny("Invalid stored primary project."));
    }
    Ok(result)
}

// JSON.stringify(1.0) emits 1 in the pinned JS reader/writer. Compare
// numeric representations as JSON numbers rather than as Rust storage variants.
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|w| equivalent(v, w)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, w)| equivalent(v, w))
        }
        _ => a == b,
    }
}

fn load(store: &Store) -> io::Result<(Value, Vec<u8>)> {
    require_marker(store)?;
    let Slot::Valid(v, raw) = store.read_slot(CFG)? else {
        return Err(deny("Fixture registry configuration unavailable."));
    };
    let safe = config::normalize(&v, &store.root, &store.root).map_err(io::Error::other)?;
    let mut base = safe.clone();
    let mut assigned = HashSet::new();
    for (a, e) in records(&mut base)?.iter() {
        if alias(a)? != a {
            return Err(deny("Stored alias must be exact."));
        }
        for p in entry_paths(store, e)? {
            if !assigned.insert(p) {
                return Err(deny("Stored workspace paths are duplicated."));
            }
        }
        context(&e["context"], &Value::Null)?;
        if e["validationRules"] != json!({}) {
            return Err(deny("Fixture cannot register validation actions."));
        }
    }
    base["workspaces"] = json!({});
    if base != seed(store)? || !equivalent(&safe, &v) {
        return Err(deny("Unexpected registry data or policy."));
    }
    Ok((safe, raw))
}

const BOOTSTRAP_PRESET: [(&str, &str); 2] = [("SampleDocs", "alpha"), ("SampleLibrary", "beta")];

fn initialize(store: &Store, preset: &[(&str, &str)]) -> io::Result<()> {
    if store.root.to_str().is_none() {
        return Err(deny("Fixture path must be UTF-8."));
    }
    require_empty(store)?;
    let _guard = store.lock()?;
    require_empty(store)?;
    let projects = store.root.join("projects");
    let mut cfg = seed(store)?;
    for (name, project) in preset {
        // Preset aliases and paths are fixed in code; no user input is accepted.
        cfg["workspaces"][name] = json!({"path":projects.join(project)});
    }
    let config = bounded_json(
        &config::normalize(&cfg, &store.root, &store.root).map_err(io::Error::other)?,
    )?;
    make_dir(&projects)?;
    for name in PROJECTS {
        make_dir(&projects.join(name))?;
    }
    // A new reader only recognizes the fixture once the full initial config
    // is published and synced. No edit/backup steps or project contents.
    store.publish(CFG, &config)?;
    store.publish(MARKER, &bounded_json(&marker())?)
}

pub fn init(store: &Store) -> io::Result<Value> {
    initialize(store, &[])?;
    Ok(json!({"ok":true,"syntheticFixture":true,"projects":PROJECTS,"aliases":[]}))
}

/// Initialize the desktop's own freshly-created disposable profile. Existing
/// directories with any contents other than the registry lock are rejected.
pub fn bootstrap(store: &Store) -> io::Result<Value> {
    initialize(store, &BOOTSTRAP_PRESET)?;
    Ok(json!({"ok":true,"syntheticFixture":true,"aliases":BOOTSTRAP_PRESET.map(|(name,_)|name)}))
}

pub fn list(store: &Store) -> io::Result<Value> {
    require_marker(store)?;
    let _guard = store.lock()?;
    let (mut cfg, _) = load(store)?;
    let mut aliases = records(&mut cfg)?.keys().cloned().collect::<Vec<_>>();
    crate::workspace::alias_sort(&mut aliases);
    Ok(json!({"ok":true,"syntheticFixture":true,"aliases":aliases}))
}

fn context(input: &Value, current: &Value) -> io::Result<Value> {
    let mut result = current.as_object().cloned().unwrap_or_default();
    for key in ["includeRoots", "excludePaths"] {
        if let Some(v) = input
            .get(key)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
        {
            let values = parse_list(Some(v), &[])?;
            if values.iter().any(|p| {
                Path::new(p).is_absolute() || p.contains('\\') || p.split('/').any(|s| s == "..")
            }) {
                return Err(deny("Fixture context entries must stay project-relative."));
            }
            result.insert(key.into(), json!(values));
        }
    }
    if let Some(v) = input.get("snapshotMaxFiles").filter(|v| !v.is_null()) {
        let n = match v {
            Value::Bool(v) => Some(u8::from(*v) as f64),
            Value::Number(v) => v.as_f64(),
            Value::String(v) if config::trim(v).is_empty() => Some(0.0),
            Value::String(v) => config::trim(v).parse::<f64>().ok(),
            _ => None,
        }
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| deny("Snapshot limit must be a non-negative finite number."))?;
        result.insert(
            "snapshotMaxFiles".into(),
            json!(if n == 0.0 { 3000.0 } else { n }),
        );
    }
    Ok(Value::Object(result))
}

pub fn edit(store: &Store, payload: &Value) -> io::Result<Value> {
    require_marker(store)?;
    if !payload.is_object() {
        return Err(deny("Expected a workspace editor object."));
    }
    let _guard = store.lock()?;
    let (mut cfg, previous) = load(store)?;
    let action = text(payload.get("action"))
        .filter(|s| !s.is_empty())
        .unwrap_or("upsert")
        .to_ascii_lowercase();
    let name = alias(
        text(payload.get("alias"))
            .filter(|s| !s.is_empty())
            .or_else(|| text(payload.get("workspace")))
            .unwrap_or(""),
    )?;
    let workspaces = records(&mut cfg)?;
    let receipt = match action.as_str() {
        "delete" | "clear" => {
            if payload["confirmDelete"] != true && payload["confirmClear"] != true {
                return Err(deny("Metadata removal requires explicit confirmation."));
            }
            if workspaces.remove(name).is_none() {
                return Err(deny("Fixture workspace is not configured."));
            }
            json!({"ok":true,"changed":[format!("workspaces.{name}")],"message":format!("Removed workspace '{name}'.")})
        }
        "upsert" => {
            let source = payload
                .get("workspaceConfig")
                .filter(|v| v.is_object())
                .unwrap_or(payload);
            let original = alias(
                text(source.get("originalAlias"))
                    .filter(|s| !s.is_empty())
                    .or_else(|| text(payload.get("originalAlias")))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name),
            )?;
            let mode = config::trim(
                text(source.get("mode"))
                    .filter(|s| !s.is_empty())
                    .or_else(|| text(payload.get("mode")))
                    .unwrap_or(""),
            )
            .to_ascii_lowercase();
            if !matches!(mode.as_str(), "" | "create" | "update") {
                return Err(deny("Unexpected fixture edit mode."));
            }
            if mode == "create" && (original != name || workspaces.contains_key(name))
                || mode == "update" && !workspaces.contains_key(original)
                || original != name && workspaces.contains_key(name)
            {
                return Err(deny(
                    "Workspace alias is absent, already in use, or cannot be created by rename.",
                ));
            }
            let existing = workspaces.get(original).cloned().unwrap_or(Value::Null);
            let current = parse_list(existing.get("sourcePaths"), &[])?;
            let explicit = first(source.get("sourcePaths"), source.get("paths"));
            let mut paths = parse_list(explicit, if explicit.is_some() { &[] } else { &current })?;
            if let Some(p) = text(source.get("path")).filter(|v| !v.is_empty()) {
                if explicit.is_some() {
                    paths.insert(0, p.into());
                } else if paths.is_empty() {
                    paths.push(p.into());
                } else {
                    paths[0] = p.into();
                }
            }
            let mut seen = HashSet::new();
            let paths = paths
                .iter()
                .map(|s| project_path(store, s))
                .collect::<io::Result<Vec<_>>>()?
                .into_iter()
                .filter(|p| seen.insert(p.clone()))
                .collect::<Vec<_>>();
            let Some(primary) = paths.first() else {
                return Err(deny("At least one fixture project path is required."));
            };
            for (_alias, other) in workspaces.iter().filter(|(a, _)| a.as_str() != original) {
                let claimed = entry_paths(store, other)?;
                if paths.iter().any(|p| claimed.contains(p)) {
                    return Err(deny(
                        "Fixture project path already belongs to another workspace.",
                    ));
                }
            }
            let slug = text(source.get("repoSlug"))
                .filter(|s| !s.is_empty())
                .or_else(|| text(existing.get("repoSlug")))
                .unwrap_or("");
            if slug.len() > 256 || slug.chars().any(char::is_control) {
                return Err(deny("Invalid fixture repository label."));
            }
            let next = json!({"path":primary,"sourcePaths":paths,"repoSlug":slug,"context":context(&source["context"],&existing["context"])?,"validationRules":{}});
            if original != name {
                workspaces.remove(original);
            }
            workspaces.insert(name.into(), next);
            let same = original == name;
            json!({"ok":true,"changed":if same{vec![format!("workspaces.{name}")]}else{vec![format!("workspaces.{original}"),format!("workspaces.{name}")]},
                "renamedFrom":if same{""}else{original},"message":if same{format!("Saved workspace '{name}'.")}else{format!("Renamed workspace '{original}' to '{name}'.")}})
        }
        _ => return Err(deny("Unknown fixture workspace action.")),
    };
    let output = config::normalize(&cfg, &store.root, &store.root).map_err(io::Error::other)?;
    let bytes = bounded_json(&output)?;
    store.read_slot(BACKUP)?;
    store.publish(BACKUP, &previous)?;
    store.publish(CFG, &bytes)?;
    Ok(receipt)
}
