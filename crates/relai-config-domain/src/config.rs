use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

const EXCLUDED: &[&str] = &[
    ".git",
    "node_modules",
    "build",
    "dist",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".dart_tool",
    ".gradle",
    "target",
    "obj",
    "vendor",
    ".venv",
    "venv",
    ".claude/skills",
    ".superpowers",
    ".rel-ai-mcp-state",
];

pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

pub fn string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n
            .to_string()
            .strip_suffix(".0")
            .map(str::to_owned)
            .unwrap_or_else(|| n.to_string()),
        Value::String(s) => s.clone(),
        Value::Array(xs) => xs
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn get_string(v: Option<&Value>, default: &str) -> String {
    v.filter(|v| !v.is_null())
        .map(string)
        .unwrap_or_else(|| default.to_owned())
}

pub fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
        && v.as_f64() != Some(0.0)
        && v.as_str() != Some("")
}

fn boolean(v: Option<&Value>, default: bool) -> bool {
    match get_string(v, "").to_ascii_lowercase().as_str() {
        "true" => true,
        "false" => false,
        _ => default,
    }
}

// Single normalization rule for configured policy, used by the dashboard and
// the regular config reader. A saved string "true" has historically enabled it.
pub(crate) fn project_file_access(raw: &Value) -> bool {
    boolean(raw["projectAccess"].get("directFilesystem"), false)
}

pub fn number(v: Option<&Value>) -> Option<f64> {
    let value = match v? {
        Value::Null => 0.0,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Number(n) => n.as_f64()?,
        Value::Object(_) => return None,
        v => {
            let text = string(v);
            let text = trim(&text);
            if text.is_empty() {
                return Some(0.0);
            }
            let prefix = text.get(..2).unwrap_or("");
            let radix = match prefix {
                "0x" | "0X" => 16,
                "0o" | "0O" => 8,
                "0b" | "0B" => 2,
                _ => 0,
            };
            if radix != 0 {
                let digits = &text[2..];
                if digits.is_empty() {
                    return None;
                }
                digits.chars().try_fold(0.0, |n, c| {
                    c.to_digit(radix)
                        .map(|x| n * f64::from(radix) + f64::from(x))
                })?
            } else {
                text.parse().ok()?
            }
        }
    };
    value.is_finite().then_some(value)
}

fn integer(v: Option<&Value>, min: u64, max: u64, fallback: u64) -> u64 {
    number(v)
        .map(|n| n.floor().clamp(min as f64, max as f64) as u64)
        .unwrap_or(fallback)
}

fn strings(v: Option<&Value>, defaults: &[&str]) -> Vec<String> {
    if v.is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
        return defaults.iter().map(|s| (*s).into()).collect();
    }
    let v = v.unwrap();
    let items = match v.as_array() {
        Some(xs) => xs.iter().map(string).collect(),
        None => string(v)
            .split([',', '\n'])
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    };
    items
        .into_iter()
        .map(|s| trim(&s).to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn process_keys(v: Option<&Value>) -> Vec<String> {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return vec![];
    };
    let items = match v.as_array() {
        Some(xs) => xs.iter().filter(|x| truthy(x)).map(string).collect(),
        None => string(v)
            .split(|c: char| c == ',' || trim(c.encode_utf8(&mut [0; 4])).is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    };
    let mut seen = HashSet::new();
    items
        .into_iter()
        .map(|s| trim(&s).to_owned())
        .filter(|s| !s.is_empty() && !s.contains(['=', '\0']) && seen.insert(s.clone()))
        .collect()
}

fn expanded(input: &str, home: &Path) -> PathBuf {
    match input {
        "~" => home.into(),
        _ if input.starts_with("~/") => {
            let suffix = &input[2..];
            let joined = crate::lexical_absolute(&home.join(suffix.trim_start_matches('/')));
            // The release's POSIX path.join preserves a final slash. This
            // distinction matters if the configured audit target is a file.
            #[cfg(unix)]
            if suffix.ends_with('/')
                || (suffix.is_empty() && home.as_os_str().as_encoded_bytes().ends_with(b"/"))
            {
                let mut with_separator = joined;
                with_separator.push("");
                return with_separator;
            }
            joined
        }
        _ => PathBuf::from(input),
    }
}

fn absolute(input: PathBuf, cwd: &Path) -> PathBuf {
    if input.is_absolute() {
        input
    } else {
        crate::lexical_absolute(&cwd.join(input))
    }
}

fn workspace_key(s: &str) -> String {
    let path = Path::new(s);
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => (),
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    let text = out.to_string_lossy();
    let normalized = if text.is_empty() { "." } else { &text };
    // The POSIX release strips trailing slashes and backslashes, but
    // never the absolute root itself. On POSIX a backslash is otherwise
    // literal text; keep the original configured path in the output.
    let stripped = normalized.trim_end_matches(['/', '\\']);
    #[cfg(unix)]
    return if stripped.is_empty() && normalized.starts_with('/') {
        "/".into()
    } else {
        stripped.into()
    };
    #[cfg(not(unix))]
    let key = if stripped.is_empty() || out.parent().is_none() && out.has_root() {
        normalized
    } else {
        stripped
    };
    #[cfg(not(unix))]
    {
        if cfg!(windows) {
            key.to_lowercase()
        } else {
            key.into()
        }
    }
}

/// Normalize the schema from 1.3.0 without touching disk or granting any capability.
pub fn normalize(v: &Value, home: &Path, cwd: &Path) -> Result<Value, String> {
    let default_state = home.join(".rel-ai-mcp");
    let state = get_string(v.get("stateDir"), "");
    let state_dir = if state.is_empty() {
        default_state
    } else {
        absolute(expanded(&state, home), cwd)
    };
    let audit = get_string(v.get("auditLogPath"), "");
    let audit_path = if audit.is_empty() {
        crate::lexical_absolute(&state_dir.join("audit.jsonl"))
    } else {
        absolute(expanded(&audit, home), cwd)
    };

    let telemetry = &v["telemetry"];
    let diagnostics_default = telemetry.get("enabled") != Some(&Value::Bool(false));
    let diagnostics = boolean(
        telemetry.get("diagnosticsEnabled"),
        diagnostics_default || telemetry.get("diagnosticsEnabled").is_some(),
    );
    let extensions = v["extensions"]["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .take(20);
    let mut sources = Vec::new();
    for (index, source) in extensions.enumerate() {
        if let Some(unexpected) = source
            .keys()
            .find(|key| *key != "repositoryUrl" && *key != "catalogUrl")
        {
            return Err(format!(
                "extensions.sources[{index}]: unrecognized key {unexpected:?}"
            ));
        }
        sources.push(json!({
            "repositoryUrl": trim(&get_string(source.get("repositoryUrl"), "")),
            "catalogUrl": trim(&get_string(source.get("catalogUrl"), "")),
        }));
    }

    let mut workspaces = serde_json::Map::new();
    for (alias, w) in v["workspaces"].as_object().into_iter().flatten() {
        let primary = get_string(w.get("path"), "");
        let mut seen = HashSet::new();
        let source_paths = std::iter::once(primary.clone())
            .chain(strings(w.get("sourcePaths"), &[]))
            .map(|s| trim(&s).to_owned())
            .filter(|s| !s.is_empty() && seen.insert(workspace_key(s)))
            .collect::<Vec<_>>();
        let ctx = &w["context"];
        workspaces.insert(
            alias.clone(),
            json!({
                "path": source_paths.first().unwrap_or(&primary),
                "sourcePaths": source_paths,
                "repoSlug": get_string(w.get("repoSlug"), ""),
                "context": {
                    "snapshotMaxFiles": integer(ctx.get("snapshotMaxFiles"), 1, 100000, 3000),
                    "includeRoots": strings(ctx.get("includeRoots"), &[]),
                    "excludePaths": strings(ctx.get("excludePaths"), EXCLUDED),
                },
                "validationRules": w["validationRules"].as_object().cloned().unwrap_or_default(),
            }),
        );
    }
    Ok(json!({
        "version": 7,
        "stateDir": state_dir,
        "auditLogPath": audit_path,
        "trustedBudgetMultiplier": number(v.get("trustedBudgetMultiplier")).filter(|n| (1.0..=10.0).contains(n)).map(|n| n.floor() as u64).unwrap_or(2),
        "productUx": {
            "staleHours": integer(v["productUx"].get("staleHours"), 1, 8760, 24),
            "enableStateExport": boolean(v["productUx"].get("enableStateExport"), true),
        },
        "knowledge": { "maxBootstrapBytes": integer(v["knowledge"].get("maxBootstrapBytes"), 1024, 16384, 4096) },
        "computerControl": { "enabled": boolean(v["computerControl"].get("enabled"), false) },
        "projectAccess": { "directFilesystem": project_file_access(v) },
        "machineAccess": { "enabled": boolean(v["machineAccess"].get("enabled"), false) },
        "deviceAccess": { "serial": {
            "enabled": boolean(v["deviceAccess"]["serial"].get("enabled"), false),
            "allowWrite": boolean(v["deviceAccess"]["serial"].get("allowWrite"), false),
            "approvedPorts": strings(v["deviceAccess"]["serial"].get("approvedPorts"), &[])
                .into_iter().filter(|p| p.encode_utf16().count() <= 260 && !p.chars().any(char::is_control))
                .take(32).collect::<Vec<_>>(),
        }, "ssh": {
            "enabled": boolean(v["deviceAccess"]["ssh"].get("enabled"), false),
            "allowInput": boolean(v["deviceAccess"]["ssh"].get("allowInput"), false),
            "approvedHosts": strings(v["deviceAccess"]["ssh"].get("approvedHosts"), &[])
                .into_iter().filter(|host| host.len() <= 253 && !host.chars().any(char::is_control))
                .take(32).collect::<Vec<_>>(),
            "executable": trim(&get_string(v["deviceAccess"]["ssh"].get("executable"), "")),
        } },
        "release": {
            "minimumReadinessScore": integer(v["release"].get("minimumReadinessScore"), 0, 100, 80),
            "requireHttpToken": boolean(v["release"].get("requireHttpToken"), true),
        },
        "telemetry": {
            "diagnosticsEnabled": diagnostics,
            "endpoint": trim(&get_string(telemetry.get("endpoint"), "")),
            "sampleRatio": number(telemetry.get("sampleRatio")).map(|n| n.clamp(0.0, 1.0)).unwrap_or(1.0),
        },
        "processEnvironment": { "allow": process_keys(v["processEnvironment"].get("allow")) },
        "extensions": { "sources": sources },
        "workspaces": workspaces,
    }))
}

#[cfg(test)]
mod serial_config_tests {
    use super::*;
    #[test]
    fn serial_access_is_off_by_default_and_requires_exact_ports() {
        let normalized = |raw| normalize(&raw, Path::new("/home/test"), Path::new("/tmp")).unwrap();
        let default = normalized(json!({}));
        assert_eq!(default["deviceAccess"]["serial"]["enabled"], false);
        assert_eq!(
            default["deviceAccess"]["serial"]["approvedPorts"],
            json!([])
        );
        assert_eq!(default["deviceAccess"]["ssh"]["enabled"], false);
        assert_eq!(default["deviceAccess"]["ssh"]["allowInput"], false);
        assert_eq!(default["deviceAccess"]["ssh"]["approvedHosts"], json!([]));
        let enabled = normalized(
            json!({"deviceAccess":{"serial":{"enabled":true,"allowWrite":false,
            "approvedPorts":["COM12","", "bad\nport","/dev/ttyUSB0"]}}}),
        );
        assert_eq!(enabled["deviceAccess"]["serial"]["enabled"], true);
        assert_eq!(
            enabled["deviceAccess"]["serial"]["approvedPorts"],
            json!(["COM12", "/dev/ttyUSB0"])
        );
        let ssh = normalized(json!({"deviceAccess":{"ssh":{"enabled":true,
            "allowInput":false,"approvedHosts":["router.local","router\nhost"],
            "executable":"/usr/bin/ssh"}}}));
        assert_eq!(
            ssh["deviceAccess"]["ssh"]["approvedHosts"],
            json!(["router.local"])
        );
        assert_eq!(ssh["deviceAccess"]["ssh"]["executable"], "/usr/bin/ssh");
    }
}

#[cfg(all(test, unix))]
mod posix_config_path_tests {
    use super::*;

    #[test]
    fn home_join_keeps_the_users_explicit_directory_shape() {
        let out = normalize(
            &json!({"stateDir":"~/relay/","auditLogPath":"~/relay/audit.jsonl/"}),
            Path::new("/home/example"),
            Path::new("/cwd"),
        )
        .unwrap();
        assert_eq!(out["stateDir"], "/home/example/relay/");
        assert_eq!(out["auditLogPath"], "/home/example/relay/audit.jsonl/");
        let stable = normalize(&out, Path::new("/home/example"), Path::new("/cwd")).unwrap();
        assert_eq!(stable, out);
    }

    #[test]
    fn workspace_dedup_preserves_only_the_first_stock_equivalent_spelling() {
        let out = normalize(
            &json!({"workspaces":{"example":{"path":"/base","sourcePaths":[
                "/base/./","/\\","/","x\\","x","\\","\\\\","./","../files","other/../../files"
            ]}}}),
            Path::new("/home/example"),
            Path::new("/cwd"),
        )
        .unwrap();
        assert_eq!(
            out["workspaces"]["example"]["sourcePaths"],
            json!(["/base", "/\\", "x\\", "\\", "./", "../files"])
        );
    }
}
