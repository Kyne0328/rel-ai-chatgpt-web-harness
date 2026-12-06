use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub code: &'static str,
    pub message: String,
    pub input: String,
    pub input_source: &'static str,
    pub status: &'static str,
    pub reason: &'static str,
    pub aliases: Vec<String>,
}

#[derive(Debug)]
pub enum ResolveError {
    Selection(Box<Denial>),
    UnsafeOrUnavailable(String),
}

impl ResolveError {
    pub fn as_json(&self) -> Value {
        match self {
            Self::UnsafeOrUnavailable(message) => json!({ "message":message }),
            Self::Selection(d) => {
                let allowed = if d.aliases.is_empty() {
                    "Configure a workspace before starting a task.".into()
                } else {
                    format!(
                        "Use one configured workspace alias: {}.",
                        d.aliases.join(", ")
                    )
                };
                json!({
                    "code": d.code, "message": d.message,
                    "source": "rel-ai-mcp-workspace", "operation": "workspace_resolution",
                    "retryable": false, "requiresUserConfirmation": false,
                    "workspaceInput": d.input, "workspaceInputSource": d.input_source,
                    "workspaceMatchStatus": d.status, "workspaceResolutionFailure": d.reason,
                    "configuredWorkspaceAliases": d.aliases, "allowedAlternatives": [allowed],
                })
            }
        }
    }
}

#[derive(Debug)]
pub struct Workspace {
    pub alias: String,
    pub root: PathBuf,
    pub source_paths: Value,
    pub repo_slug: String,
    pub context: Value,
    pub validation_rules: Value,
}

// The fixture lane verifies the Linux baseline. Locale-sensitive ordering and Windows
// drive, UNC and extended-path canonical forms require native OS-specific checks.
pub fn alias_sort(list: &mut [String]) {
    list.sort_by(|l, r| {
        l.to_lowercase()
            .cmp(&r.to_lowercase())
            .then_with(|| r.cmp(l))
    });
}

pub fn resolve(config: &Value, raw: &str) -> Result<Workspace, ResolveError> {
    let input = crate::config::trim(raw);
    let workspaces = config["workspaces"].as_object();
    let mut aliases = workspaces
        .into_iter()
        .flat_map(|map| map.keys().cloned())
        .collect::<Vec<_>>();
    alias_sort(&mut aliases);
    let refuse = |code, message, input_source, status, reason, aliases: &[String]| {
        ResolveError::Selection(Box::new(Denial {
            code,
            message,
            input: input.into(),
            input_source,
            status,
            reason,
            aliases: aliases.iter().take(100).cloned().collect(),
        }))
    };
    if input.is_empty() {
        return Err(refuse(
            "WORKSPACE_INPUT_OMITTED",
            "A configured workspace alias is required; the workspace argument was omitted.".into(),
            "tool_argument",
            "not_attempted",
            "workspace_argument_omitted",
            &aliases,
        ));
    }
    if input == "." {
        return Err(refuse("WORKSPACE_AMBIGUOUS_RELATIVE_INPUT",
            "Workspace '.' is ambiguous and is not resolved against the server process directory. Pass a configured workspace alias.".into(),
            "tool_argument", "rejected_ambiguous_input", "explicit_dot_has_no_authoritative_client_base", &aliases));
    }
    let entry = |alias: &str| workspaces.and_then(|map| map.get(alias));
    let alias =
        if entry(input).is_some() {
            input
        } else if Path::new(input).is_absolute() {
            let found =
                fs::canonicalize(input).map_err(|_| {
                    refuse("WORKSPACE_PATH_UNAVAILABLE",
            "The supplied absolute workspace path does not exist or cannot be resolved.".into(),
            "configured_path", "path_unavailable", "workspace_path_missing_or_unreadable", &aliases)
                })?;
            let candidates = aliases
                .iter()
                .filter(|alias| {
                    entry(alias)
                        .and_then(|w| w["path"].as_str())
                        .filter(|p| Path::new(p).is_absolute())
                        .and_then(|p| fs::canonicalize(p).ok())
                        .is_some_and(|p| p == found)
                })
                .cloned()
                .collect::<Vec<_>>();
            match candidates.len() {
                0 => {
                    return Err(refuse(
                        "WORKSPACE_PATH_NOT_CONFIGURED",
                        "The supplied path does not exactly match any configured workspace.".into(),
                        "configured_path",
                        "no_configured_path_match",
                        "canonical_path_not_configured",
                        &aliases,
                    ));
                }
                1 => aliases
                    .iter()
                    .find(|alias| **alias == candidates[0])
                    .expect("known alias"),
                _ => {
                    return Err(refuse(
                        "WORKSPACE_PATH_AMBIGUOUS",
                        "The supplied workspace path matches more than one configured workspace."
                            .into(),
                        "configured_path",
                        "ambiguous_configured_path_match",
                        "multiple_configured_workspaces_share_canonical_path",
                        &candidates,
                    ));
                }
            }
        } else if input.len() > 80
            || !input
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err(refuse(
                "WORKSPACE_ALIAS_INVALID",
                format!("Invalid workspace alias: {input}"),
                "tool_argument",
                "invalid_alias",
                "workspace_alias_syntax_invalid",
                &aliases,
            ));
        } else {
            return Err(refuse(
                "WORKSPACE_NOT_CONFIGURED",
                format!("Workspace '{input}' is not configured."),
                "tool_argument",
                "no_configured_alias_match",
                "workspace_alias_not_configured",
                &aliases,
            ));
        };
    let item = entry(alias).expect("configured alias");
    let path = item["path"].as_str().unwrap_or_default();
    crate::workspace_root(path, &format!("Workspace '{alias}' path"))
        .map_err(ResolveError::UnsafeOrUnavailable)?;
    let resolved = fs::canonicalize(path).map_err(|_| {
        ResolveError::UnsafeOrUnavailable(format!(
            "Workspace '{alias}' path does not exist: {path}"
        ))
    })?;
    crate::workspace_root(
        &resolved.to_string_lossy(),
        &format!("Workspace '{alias}' resolved path"),
    )
    .map_err(ResolveError::UnsafeOrUnavailable)?;
    Ok(Workspace {
        alias: alias.to_owned(),
        root: resolved,
        source_paths: item["sourcePaths"].clone(),
        repo_slug: item["repoSlug"].as_str().unwrap_or_default().to_owned(),
        context: item["context"].clone(),
        validation_rules: item["validationRules"].clone(),
    })
}

impl Workspace {
    pub fn as_json(&self) -> Value {
        json!({
            "alias":self.alias, "path":self.root, "sourcePaths":self.source_paths,
            "repoSlug":self.repo_slug, "context":self.context, "validationRules":self.validation_rules,
        })
    }
}
