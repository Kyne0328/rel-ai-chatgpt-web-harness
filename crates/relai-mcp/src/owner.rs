//! Owner-provided startup config and finite grants. Nothing here sees a
//! request; configured workspace membership alone grants no read authority.
use crate::MAX_FRAME;
#[cfg(target_os = "linux")]
use crate::workspace;
use relai_read_action::ReadGrant;
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::io::Read;
use std::{env, path::Path};

pub fn load_config_and_read_grant(
    path: &Path,
) -> Result<(Value, Option<ReadGrant>), Box<dyn std::error::Error>> {
    if !path.is_absolute() {
        return Err("The explicit configuration path must be absolute".into());
    }
    #[cfg(target_os = "linux")]
    let data: Value = serde_json::from_reader(std::fs::File::open(path)?.take(MAX_FRAME))?;
    #[cfg(target_os = "macos")]
    let data = relai_read_action::with_resident_macos_io(|| owned_macos_config(path))?;
    #[cfg(windows)]
    let data = relai_config_domain::ConfigLocation::from_parts(
        env::home_dir().ok_or("Home directory unavailable")?,
        env::current_dir()?,
        Some(path.as_os_str().to_owned()),
        None,
    )?
    .read_owned_windows_primary(MAX_FRAME)?;
    let cfg = relai_config_domain::config::normalize(
        &data,
        &env::home_dir().ok_or("Home directory unavailable")?,
        &env::current_dir()?,
    )?;
    let labels = |name| -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
        match env::var(name) {
            Ok(value) if value.len() <= 200_000 => Ok(Some(serde_json::from_str(&value)?)),
            Err(env::VarError::NotPresent) => Ok(None),
            _ => Err("Invalid explicit Read grant parameter.".into()),
        }
    };
    let exact_files = labels("REL_AI_MCP_READ_PATHS")?;
    let exact_dirs = labels("REL_AI_MCP_READ_DIRECTORIES")?;
    let grant = match (env::var("REL_AI_MCP_READ_WORKSPACE"), exact_files, exact_dirs) {
        (Ok(alias), files, dirs) if files.is_some() || dirs.is_some() => {
            Some(configured_grant(&cfg, &alias, files.unwrap_or_default(), dirs.unwrap_or_default())?)
        }
        (Err(env::VarError::NotPresent), None, None) => None,
        _ => return Err("Provide an owner-selected workspace and exact Read file or directory labels, or neither.".into()),
    };
    Ok((cfg, grant))
}

#[cfg(target_os = "linux")]
fn configured_workspace_spellings<'a>(
    cfg: &'a Value,
    selected: &'a workspace::Workspace,
) -> [&'a str; 2] {
    let Some(rows) = cfg["workspaces"]
        .as_object()
        .filter(|rows| rows.len() <= 100)
    else {
        return ["", ""];
    };
    let Some(canonical) = selected.root.to_str() else {
        return ["", ""];
    };
    // Path-like config aliases have name precedence in the released resolver.
    if rows.contains_key(canonical)
        || !workspace::resolve(cfg, canonical)
            .is_ok_and(|found| found.alias == selected.alias && found.root == selected.root)
    {
        return ["", ""];
    }
    let original = rows
        .get(&selected.alias)
        .and_then(|entry| entry["path"].as_str())
        .filter(|name| !rows.contains_key(*name))
        .unwrap_or("");
    [canonical, original]
}

#[cfg(target_os = "linux")]
pub fn configured_grant(
    cfg: &Value,
    alias: &str,
    paths: Vec<String>,
    directories: Vec<String>,
) -> Result<ReadGrant, &'static str> {
    if cfg["workspaces"].get(alias).is_none() {
        return Err("Grant workspace unavailable.");
    }
    let ws = workspace::resolve(cfg, alias).map_err(|_| "Grant workspace unavailable.")?;
    let has_secondary = paths.iter().any(|p| p.starts_with("source:"));
    let sources = if has_secondary {
        ws.source_paths
            .as_array()
            .ok_or("Invalid configured Read sources.")?
            .iter()
            .map(|p| {
                p.as_str()
                    .map(std::path::PathBuf::from)
                    .ok_or("Invalid configured Read sources.")
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    let exclusions = if directories.is_empty() {
        Vec::new()
    } else {
        ws.context["excludePaths"]
            .as_array()
            .ok_or("Invalid configured Read exclusions.")?
            .iter()
            .map(|p| {
                p.as_str()
                    .map(str::to_owned)
                    .ok_or("Invalid configured Read exclusions.")
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    let grant = relai_read_action::ReadGrant::new_local_stdio(
        alias,
        &ws.root,
        &sources,
        paths,
        directories,
        exclusions,
    )?;
    Ok(grant.with_owned_workspace_spellings(configured_workspace_spellings(cfg, &ws)))
}

#[cfg(windows)]
pub fn configured_grant(
    cfg: &Value,
    alias: &str,
    paths: Vec<String>,
    directories: Vec<String>,
) -> Result<ReadGrant, &'static str> {
    if !directories.is_empty() {
        return Err("Windows local Read supports only exact file grants.");
    }
    let raw = cfg["workspaces"].get(alias).and_then(|item| item["path"].as_str())
        .ok_or("Grant workspace unavailable.")?;
    if Path::new(raw).components().any(|part| part == std::path::Component::ParentDir) {
        return Err("Grant workspace unavailable.");
    }
    // Do not canonicalize the configured spelling: the pinned tree rejects
    // reparse points itself instead of letting a resolver follow them first.
    let root = relai_config_domain::workspace_root(raw, "Configured project")
        .map_err(|_| "Grant workspace unavailable.")?;
    ReadGrant::new(alias, &root, paths)
}

#[cfg(target_os = "macos")]
fn owned_macos_config(path: &Path) -> std::io::Result<Value> {
    use relai_config_domain::storage::{
        Slot, c_name, changed, open_directory, read_slot, verify_snapshot,
    };
    use std::os::unix::fs::MetadataExt;

    let unavailable =
        || std::io::Error::other("The explicit owner configuration is unavailable or unsafe.");
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(unavailable());
    }
    let parent = path.parent().ok_or_else(unavailable)?;
    let name = c_name(path.file_name().ok_or_else(unavailable)?).map_err(|_| unavailable())?;
    let dir = open_directory(parent).map_err(|_| unavailable())?;
    relai_read_action::verify_local_macos_directory(&dir).map_err(|_| unavailable())?;
    let before = dir.metadata().map_err(|_| unavailable())?;
    let Slot::Valid(snapshot, value) = read_slot(&dir, &name).map_err(|_| unavailable())? else {
        return Err(unavailable());
    };
    if snapshot.bytes().len() as u64 > MAX_FRAME {
        return Err(unavailable());
    }
    let again = open_directory(parent).map_err(|_| changed())?;
    relai_read_action::verify_local_macos_directory(&again).map_err(|_| changed())?;
    let now = again.metadata().map_err(|_| changed())?;
    if (now.dev(), now.ino()) != (before.dev(), before.ino()) {
        return Err(changed());
    }
    verify_snapshot(&again, &name, &snapshot).map_err(|_| changed())?;
    Ok(value)
}

#[cfg(target_os = "macos")]
pub fn configured_grant(
    cfg: &Value,
    alias: &str,
    paths: Vec<String>,
    directories: Vec<String>,
) -> Result<ReadGrant, &'static str> {
    if !directories.is_empty() {
        return Err("macOS local Read supports only exact file grants.");
    }
    let raw = cfg["workspaces"]
        .get(alias)
        .and_then(|item| item["path"].as_str())
        .ok_or("Grant workspace unavailable.")?;
    if Path::new(raw)
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Err("Grant workspace unavailable.");
    }
    let root = relai_config_domain::workspace_root(raw, "Configured project")
        .map_err(|_| "Grant workspace unavailable.")?;
    // Lexical normalization only; the Darwin root pin rejects symlink paths.
    ReadGrant::new(alias, &root, paths)
}

#[cfg(all(test, target_os = "linux"))]
mod configured_read_workspace_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn path_duplicates_disable_path_spelling_but_never_the_issued_alias() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("owned.txt"), "one configured workspace").unwrap();
        let cfg = json!({"workspaces":{
            "owner":{"path":folder.path()},
            "alias-of-same-root":{"path":folder.path()}
        }});
        let grant = configured_grant(&cfg, "owner", vec!["owned.txt".into()], vec![]).unwrap();
        for workspace in [json!(folder.path()), json!("alias-of-same-root")] {
            let request = json!({"workspace":workspace,"paths":["owned.txt"]});
            assert!(
                grant
                    .call_files(request.as_object().unwrap(), true)
                    .is_err()
            );
        }
        let request = json!({"workspace":"owner","paths":["owned.txt"]});
        assert_eq!(
            grant
                .call_files(request.as_object().unwrap(), true)
                .unwrap()["structuredContent"]["workspace"],
            "owner"
        );
    }
}
