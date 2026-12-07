//! Explicit, startup-only, single-workspace grant for local MCP fixtures.
use crate::workspace;
use serde_json::{Value, json};

pub struct ReadGrant(relai_read_action::ReadGrant);

const NAME: &str = "relai_preview_read";
const BATCH: &str = "relai_preview_read_batch";
const MAX_PATHS: usize = 8;
const GRANT_TREE: &str = "relai_preview_granted_children";
const READ_RANGES: &str = "relai_preview_read_ranges";
const COMPOSE_READS: &str = "relai_preview_compose_reads";
const MAX_COMPOSE_STEPS: usize = 4;
const EDIT_PLAN: &str = "relai_preview_edit_plan";
const SNAPSHOT: &str = "relai_preview_snapshot";
const MAX_SNAPSHOT_ENTRIES: usize = 32;
const SEARCH: &str = "relai_preview_search";
const MAX_PATTERN: usize = 400;
const MAX_MATCHES: usize = 50;
#[cfg(target_os = "linux")]
const MAX_BYTES: u64 = 96 * 1024;
#[cfg(target_os = "linux")]
const MANIFESTS: &[&str] = &[
    "package.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "pyproject.toml",
    "requirements.txt",
    "Cargo.toml",
    "go.mod",
    "pubspec.yaml",
    "Makefile",
];
const REFUSED: &str = "Read denied or file unavailable.";

#[cfg(target_os = "linux")]
fn configured_workspace_spellings<'a>(cfg: &'a Value, selected: &'a workspace::Workspace) -> [&'a str; 2] {
    let Some(rows) = cfg["workspaces"].as_object().filter(|rows| rows.len() <= 100) else {
        return ["", ""];
    };
    let Some(canonical) = selected.root.to_str() else { return ["", ""]; };
    // Path-like config aliases have name precedence in the released resolver.
    if rows.contains_key(canonical)
        || !workspace::resolve(cfg, canonical).is_ok_and(|found| found.alias == selected.alias && found.root == selected.root)
    {
        return ["", ""];
    }
    let original = rows.get(&selected.alias)
        .and_then(|entry| entry["path"].as_str())
        .filter(|name| !rows.contains_key(*name))
        .unwrap_or("");
    [canonical, original]
}

impl ReadGrant {
    pub fn from_environment(cfg: &Value) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let alias = std::env::var("RELAI_PREVIEW_READ_WORKSPACE");
        let paths = std::env::var("RELAI_PREVIEW_READ_PATHS");
        match (alias, paths) {
            (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => Ok(None),
            (Ok(alias), Ok(paths)) => {
                Ok(Some(Self::new(cfg, &alias, serde_json::from_str(&paths)?)?))
            }
            _ => Err("Both valid stdio read grant variables are required.".into()),
        }
    }

    pub fn new(cfg: &Value, alias: &str, paths: Vec<String>) -> Result<Self, &'static str> {
        if cfg["workspaces"].get(alias).is_none() || paths.is_empty() || paths.len() > 100 {
            return Err("Grant requires one configured alias and 1 to 100 exact paths.");
        }
        let ws = workspace::resolve(cfg, alias).map_err(|_| "Grant workspace unavailable.")?;
        relai_read_action::ReadGrant::new(alias, &ws.root, paths).map(Self)
    }

    #[cfg(target_os = "linux")]
    pub fn new_for_local_mcp(
        cfg: &Value, alias: &str, paths: Vec<String>, directories: Vec<String>
    ) -> Result<Self, &'static str> {
        if cfg["workspaces"].get(alias).is_none() { return Err("Grant workspace unavailable."); }
        let ws = workspace::resolve(cfg, alias).map_err(|_| "Grant workspace unavailable.")?;
        let has_secondary = paths.iter().any(|p| p.starts_with("source:"));
        let sources = if has_secondary {
            ws.source_paths.as_array().ok_or("Invalid configured Read sources.")?.iter()
                .map(|p| p.as_str().map(std::path::PathBuf::from).ok_or("Invalid configured Read sources."))
                .collect::<Result<Vec<_>, _>>()?
        } else { Vec::new() };
        let exclusions = if directories.is_empty() {
            Vec::new()
        } else {
            ws.context["excludePaths"].as_array().ok_or("Invalid configured Read exclusions.")?.iter()
                .map(|p| p.as_str().map(str::to_owned).ok_or("Invalid configured Read exclusions."))
                .collect::<Result<Vec<_>, _>>()?
        };
        let grant = relai_read_action::ReadGrant::new_local_stdio(alias, &ws.root, &sources, paths, directories, exclusions)?;
        Ok(Self(grant.with_owned_workspace_spellings(configured_workspace_spellings(cfg, &ws))))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn has_primary_grants(&self) -> bool { !self.0.paths().is_empty() }

    pub(crate) fn is_workspace(&self, alias: &str) -> bool {
        self.0.alias() == alias
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_workspace_alias(&self) -> &str {
        self.0.alias()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn stdio_session(&self) -> relai_read_action::StdioReadSession<'_> {
        relai_read_action::StdioReadSession::new(&self.0)
    }

    /// Catalog generation does not inspect descriptors or resolve paths.
    #[cfg(target_os = "linux")]
    pub(crate) fn workspace_navigation_catalog(&self) -> Vec<Value> {
        crate::workspace_profile_resource::catalog(self.0.alias(), self.0.paths())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn workspace_navigation_kind(
        &self,
        uri: &str,
    ) -> Option<crate::workspace_profile_resource::Resource> {
        crate::workspace_profile_resource::resource_for_uri(self.0.alias(), self.0.paths(), uri)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn workspace_navigation_resource(&self, uri: &str) -> Option<Value> {
        crate::workspace_profile_resource::read(self.0.alias(), self.0.paths(), uri, |path| {
            // Pinned directory descriptor, ordinary regular exact-grant file,
            // bounded metadata only. The observer is never given ungranted paths.
            if crate::workspace_profile_resource::is_fixed_manifest(path) {
                // Profile reports the positively observed name, not its bytes.
                // Tree still enforces its independent exact-read label limit.
                self.0.stable_manifest_length(path).ok()
            } else {
                self.0.with_stable_read(path, crate::released_snapshot::MAX_FILE_BYTES,
                    |_, bytes| Ok(bytes)).ok()
            }
        })
    }

    #[cfg(target_os = "linux")]
    pub fn released_read_tool(&self, connector: bool) -> Value {
        self.0.file_tool(connector)
    }

    #[cfg(target_os = "linux")]
    pub fn released_read(&self, args: &serde_json::Map<String, Value>, connector: bool) -> Result<Value, &'static str> {
        self.0.call_files(args, connector)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_snapshot_tool(&self, connector: bool) -> Value {
        crate::released_snapshot::tool(
            !connector && crate::released_snapshot::manifest_contents_available(self.0.paths()),
        )
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_snapshot(
        &self,
        args: &serde_json::Map<String, Value>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        use crate::released_snapshot::{self, MAX_FILE_BYTES, text_prefix};
        released_snapshot::call(
            args,
            self.0.alias(),
            self.0.paths(),
            !connector,
            crate::released_read::ordinary,
            |path, capture| {
                self.0.with_stable_read(path, MAX_FILE_BYTES, |reader, len| {
                    text_prefix(reader, len, capture)
                })
            },
        )
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_search_tool(&self, connector: bool) -> Value {
        let base = crate::released_search::tool();
        let base = if let Some(path) = self.single_context_path().filter(|_| !connector) {
            let portable = crate::released_search_context::single_auto_available(path);
            let scoped = crate::released_search_batch::tool(
                crate::released_search_context::tool(
                    base,
                    crate::released_search_context::single_context_omit_available(path),
                ),
                false,
            );
            if portable {
                crate::released_search_context::single_auto_tool(
                    scoped, crate::released_search_context::single_context_omit_available(path),
                )
            } else {
                scoped
            }
        } else if !connector && crate::released_search_batch::multi_available(self.0.paths()) {
            let compact = crate::released_search_batch::tool(base, true);
            let compact = if self.0.paths().len() == 2 {
                crate::released_search_batch::exact_pair_tool(compact)
            } else {
                compact
            };
            if crate::released_search_context::multi_available(self.0.paths()) {
                crate::released_search_context::multi_tool(compact, self.0.paths().len() == 2)
            } else {
                compact
            }
        } else {
            base
        };
        #[cfg(feature = "released-rust-references")]
        if !connector && crate::released_symbol_search::advertises(self.0.paths()) {
            return crate::released_symbol_search::tool(base);
        }
        base
    }

    #[cfg(target_os = "linux")]
    fn single_context_path(&self) -> Option<&str> {
        let path = self.0.paths().first()?;
        (self.0.paths().len() == 1
            && path.len() <= 256
            && crate::released_search::literal_file_selector(path)
            && crate::released_read::ordinary(path))
        .then_some(path)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_search(
        &self,
        args: &serde_json::Map<String, Value>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        use crate::{released_search, released_search_casefold};
        #[cfg(feature = "released-rust-references")]
        if !connector
            && args.get("action").and_then(Value::as_str)
                == Some(crate::released_symbol_search::ACTION)
        {
            return crate::released_symbol_search::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read_bounded(path, crate::released_symbol::MAX_FILE_BYTES)
            });
        }
        if args.contains_key("queries") {
            if connector {
                return Err(released_search::REFUSED);
            }
            let mode = args.get("mode").and_then(Value::as_str);
            if !args.contains_key("mode") || matches!(mode, Some("context" | "auto")) {
                use crate::released_search_context as context;
                let path = self.single_context_path()
                    .or_else(|| if !args.contains_key("mode") || mode == Some("context") {
                        context::exact_pair_batch_path(args, self.0.paths())
                    } else {
                        None
                    })
                    .ok_or(released_search::REFUSED)?;
                return context::call_two_query_context(args, self.0.alias(), path, || {
                    self.0.with_stable_read(path, context::MAX_FILE_BYTES, |reader, len| {
                        let mut bytes = vec![0; len as usize];
                        reader.read_exact(&mut bytes)?;
                        Ok(bytes)
                    })
                });
            }
            use crate::released_search_batch as batch;
            return batch::call(args, self.0.alias(), self.0.paths(), |path, remaining| {
                let ceiling = (*remaining).min(batch::MAX_FILE_BYTES);
                self.0.with_stable_read(path, ceiling, |reader, len| {
                    *remaining = remaining.checked_sub(len).ok_or_else(|| {
                        std::io::Error::other("Granted batch search budget exceeded")
                    })?;
                    let mut bytes = vec![0; len as usize];
                    reader.read_exact(&mut bytes)?;
                    Ok(bytes)
                })
            });
        }
        use crate::released_search_context as context;
        let explicit_context = args.get("mode").and_then(Value::as_str) == Some("context");
        let exact_ascii_context = !connector
            && ((explicit_context && self.single_context_path().is_some_and(context::single_auto_available))
                || context::multi_ascii_context(args, self.0.paths()));
        if (explicit_context
            || (!connector
                && context::inferred_context_request(args)
                && (self.single_context_path().is_some_and(context::single_auto_available)
                    || context::multi_inferred(args, self.0.paths())))
            || (!connector
                && context::auto_request(args)
                && (context::multi_available(self.0.paths())
                    || self
                        .single_context_path()
                        .is_some_and(context::single_auto_available))))
            && (args.get("ignoreCase") != Some(&Value::Bool(true)) || exact_ascii_context)
        {
            if connector {
                return Err(released_search::REFUSED);
            }
            if context::multi_available(self.0.paths()) {
                return context::call_multiple(args, self.0.alias(), self.0.paths(), |path, remaining| {
                    let ceiling = (*remaining).min(context::MAX_FILE_BYTES);
                    self.0.with_stable_read(path, ceiling, |reader,len| {
                        *remaining = remaining.checked_sub(len).ok_or_else(|| {
                            std::io::Error::other("Granted context search budget exceeded")
                        })?;
                        let mut bytes = vec![0; len as usize];
                        reader.read_exact(&mut bytes)?;
                        Ok(bytes)
                    })
                });
            }
            let path = self.single_context_path().ok_or(released_search::REFUSED)?;
            return crate::released_search_context::call(args, self.0.alias(), path, || {
                self.0.with_stable_read(path,
                    crate::released_search_context::MAX_FILE_BYTES,
                    |reader, len| {
                        let mut bytes = vec![0; len as usize];
                        reader.read_exact(&mut bytes)?;
                        Ok(bytes)
                    },
                )
            });
        }
        const _: () =
            assert!(released_search::MAX_FILE_BYTES == released_search_casefold::MAX_FILE_BYTES);
        let read = |path: &str, remaining: &mut u64| {
            let ceiling = (*remaining).min(released_search::MAX_FILE_BYTES);
            self.0.with_stable_read(path, ceiling, |reader, len| {
                *remaining = remaining
                    .checked_sub(len)
                    .ok_or_else(|| std::io::Error::other("Granted search budget exceeded"))?;
                let mut bytes = vec![0; len as usize];
                reader.read_exact(&mut bytes)?;
                Ok(bytes)
            })
        };
        let allow_compact_tab = !connector
            && self.0.paths().len() == 2
            && crate::released_search_batch::multi_available(self.0.paths())
            && self.0.paths().iter().all(|path| crate::released_search_batch::portable(path));
        let perform = |request: &serde_json::Map<String, Value>, paths: &_| {
            let literal_tab = allow_compact_tab
                && request.get("pattern").and_then(Value::as_str).is_some_and(|term| term.contains('\t'));
            if request.get("ignoreCase") == Some(&Value::Bool(true)) {
                if literal_tab {
                    released_search_casefold::call_with_tabs(
                        request, self.0.alias(), paths, crate::released_read::ordinary, read,
                    )
                } else {
                    released_search_casefold::call(
                        request, self.0.alias(), paths, crate::released_read::ordinary, read,
                    )
                }
            } else if literal_tab {
                released_search::call_with_tabs(
                    request, self.0.alias(), paths, crate::released_read::ordinary, read,
                )
            } else {
                released_search::call(
                    request,
                    self.0.alias(),
                    paths,
                    crate::released_read::ordinary,
                    read,
                )
            }
        };
        let Some(selector) = args.get("glob") else {
            return perform(args, self.0.paths());
        };
        // Narrow the original grant only. No returned or filesystem-derived
        // names are used to resolve the request; the existing held root and
        // stable descriptor reader remain its only authority.
        let selector = selector
            .as_str()
            .filter(|_| args.get("workspace").and_then(Value::as_str) == Some(self.0.alias()))
            .ok_or(released_search::REFUSED)?;
        let path = if released_search::literal_file_selector(selector)
            && self.0.paths().contains(selector)
            && crate::released_read::ordinary(selector)
        {
            selector
        } else if !connector && args.get("mode").and_then(Value::as_str) == Some("compact") {
            crate::released_search_batch::select_folder(self.0.paths(), selector)
                .map(String::as_str)
                .ok_or(released_search::REFUSED)?
        } else {
            return Err(released_search::REFUSED);
        };
        let singleton = std::collections::BTreeSet::from([path.to_owned()]);
        let mut request = args.clone();
        request.remove("glob");
        let mut result = perform(&request, &singleton)?;
        if result.get("isError") != Some(&Value::Bool(false)) {
            return Err(released_search::REFUSED);
        }
        result["structuredContent"]["glob"] = json!(selector);
        Ok(result)
    }

    #[cfg(target_os = "linux")]
    pub fn released_tool_names(&self) -> &'static [&'static str] {
        #[cfg(any(feature = "inspect-preview", feature = "released-rust-symbol"))]
        if crate::released_symbol::advertises(self.0.paths(), crate::released_read::ordinary) {
            return crate::mcp::RELEASE_SYMBOL_TOOL_NAMES;
        }
        crate::mcp::RELEASE_FILE_TOOL_NAMES
    }

    #[cfg(all(
        target_os = "linux",
        any(feature = "inspect-preview", feature = "released-rust-symbol")
    ))]
    pub(crate) fn local_typescript_symbol_available(&self) -> bool {
        crate::released_symbol::local_typescript_path(self.0.paths()).is_some()
    }

    #[cfg(all(
        target_os = "linux",
        any(feature = "inspect-preview", feature = "released-rust-symbol")
    ))]
    pub(crate) fn local_typescript_symbol(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        crate::released_symbol::call_local_typescript(args, self.0.alias(), self.0.paths(), |path| {
            self.0.read_bounded(path, crate::released_symbol::MAX_FILE_BYTES)
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn released_tools(&self, connector: bool) -> Vec<Value> {
        if !self.has_primary_grants() {
            return if connector { vec![] } else { vec![self.released_read_tool(false)] };
        }
        let tools = vec![
            self.released_read_tool(connector),
            self.released_snapshot_tool(connector),
            self.released_search_tool(connector),
        ];
        #[cfg(any(feature = "inspect-preview", feature = "released-rust-symbol"))]
        if !connector && let Some(path) = crate::released_symbol::local_typescript_path(self.0.paths()) {
            return tools
                .into_iter()
                .chain(std::iter::once(crate::released_symbol::local_typescript_tool(path)))
                .collect();
        }
        #[cfg(any(feature = "inspect-preview", feature = "released-rust-symbol"))]
        if crate::released_symbol::advertises(self.0.paths(), crate::released_read::ordinary) {
            let base = crate::released_symbol::tool();
            #[cfg(feature = "released-rust-references")]
            let base = if connector {
                base
            } else {
                crate::released_references::augment_anchored_tool(base)
            };
            let base = if connector { base } else { crate::released_symbol::local_trait_tool(base) };
            return tools.into_iter().chain(std::iter::once(base)).collect();
        }
        #[cfg(feature = "released-rust-references")]
        if !connector {
            let architecture = self.released_architecture_available().then(crate::released_architecture::tool);
            use crate::released_import_impact as impact;
            let scoped = if impact::advertises(self.0.paths()) {
                Some(crate::released_related_export::tool(impact::tool(architecture)))
            } else if impact::advertises_typescript(self.0.paths()) {
                Some(crate::released_related_export::typescript_tool(
                    impact::typescript_tool(architecture),
                ))
            } else {
                architecture
            };
            let scoped = if crate::released_grant_review::available(self.0.paths()) {
                Some(crate::released_grant_review::augment(scoped, self.0.paths().len() > 2))
            } else {
                scoped
            };
            let scoped = if crate::released_qualified_rust::available(self.0.paths()) {
                Some(crate::released_qualified_rust::augment(scoped, self.0.paths().len()))
            } else {
                scoped
            };
            let scoped = if self.released_diagnostics_available() {
                Some(crate::released_architecture::augment_diagnostics_tool(scoped))
            } else {
                scoped
            };
            if let Some(tool) = scoped {
                return tools.into_iter().chain(std::iter::once(tool)).collect();
            }
        }
        tools
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_architecture_available(&self) -> bool {
        crate::released_architecture::advertises(self.0.paths())
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_architecture(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        crate::released_architecture::call(args, self.0.alias(), self.0.paths(), |path| {
            self.0.with_stable_read(path, 256 * 1024, |_, _| Ok(())).is_ok()
        })
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_diagnostics_available(&self) -> bool {
        crate::released_architecture::advertises_diagnostics(self.0.paths())
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_diagnostics(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        crate::released_architecture::diagnostics(args, self.0.alias(), self.0.paths(), |path| {
            self.0.with_stable_read(path, 256 * 1024, |_, _| Ok(())).is_ok()
        })
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_import_impact_available(&self) -> bool {
        use crate::released_import_impact as impact;
        impact::advertises(self.0.paths()) || impact::advertises_typescript(self.0.paths())
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_import_impact(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        use crate::released_import_impact as impact;
        impact::call(args, self.0.alias(), self.0.paths(),
            |p| self.0.with_stable_read(p, impact::FILE_CAP, |_, _| Ok(())).is_ok(),
            |p| self.stable_impact_prefix(p),
        )
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    fn stable_impact_prefix(&self, path: &str) -> Option<Vec<u8>> {
        use crate::released_import_impact as impact;
        self.0.with_stable_read(path, impact::FILE_CAP, |reader, size| {
            let n = (size as usize).min(impact::PREFIX_CAP);
            let mut buf = vec![0; n];
            reader.read_exact(&mut buf)?;
            if (n as u64) != size {
                let end = buf.iter().rposition(|b| *b == b'\n')
                    .ok_or_else(|| std::io::Error::other("Bounded Impact header prefix unavailable."))?;
                buf.truncate(end + 1);
            }
            Ok(buf)
        }).ok()
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_related_export(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        use crate::released_import_impact as impact;
        crate::released_related_export::call(args, self.0.alias(), self.0.paths(), |path| {
            self.0.with_stable_read(path, impact::FILE_CAP, |reader, size| {
                let count = (size as usize).min(impact::PREFIX_CAP);
                let mut prefix = vec![0; count];
                reader.read_exact(&mut prefix)?;
                // Never accept a final candidate line cut at the read boundary.
                if count as u64 != size {
                    let end = prefix.iter().rposition(|b| *b == b'\n')
                        .ok_or_else(|| std::io::Error::other("Bounded header prefix unavailable."))?;
                    prefix.truncate(end + 1);
                }
                Ok(prefix)
            }).ok()
        })
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_grant_review_handles(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> bool {
        crate::released_grant_review::handles(self.0.paths(), args)
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_grant_review(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        use crate::released_grant_review as review;
        review::call(args, self.0.alias(), self.0.paths(), |path| {
            self.0.read_bounded(path, review::FILE_CAP).ok()
        })
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_qualified_rust_handles(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> bool {
        crate::released_qualified_rust::handles(self.0.paths(), args)
    }

    #[cfg(all(target_os = "linux", feature = "released-rust-references"))]
    pub(crate) fn released_qualified_rust(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        use crate::released_qualified_rust as navigation;
        let limit = if args.get("action").and_then(Value::as_str) == Some(navigation::TRACE) {
            navigation::MAX_TRACE_FILE_BYTES
        } else {
            navigation::MAX_BYTES
        };
        navigation::call(args, self.0.alias(), self.0.paths(), |path| {
            self.0.read_bounded(path, limit).ok()
        })
    }

    /// Display the installed local read surface, not the entire reference
    /// manifest. Only label/type metadata leaves this boundary; never return
    /// an input schema, a grant alias/path or the MCP credential.
    #[cfg(target_os = "linux")]
    pub fn dashboard_tool_catalog(&self) -> Vec<Value> {
        // The Dashboard accompanies the loopback connector, not stdio.
        self.released_tools(true)
            .into_iter()
            .filter_map(|definition| {
                let name = definition["name"].as_str()?;
                let display_name = name.strip_prefix("relai_")?.replace('_', " ");
                let parameters: Vec<_> = definition["inputSchema"]["properties"]
                    .as_object()?
                    .keys()
                    .collect();
                Some(json!({
                    "name":name,
                    "title":definition["title"].as_str()?,
                    "displayName":display_name,
                    "description":definition["description"].as_str()?,
                    "category":"Workspace tools",
                    "capabilities":["inspect"],
                    "parameters":parameters,
                }))
            })
            .collect()
    }

    #[cfg(all(
        target_os = "linux",
        any(feature = "inspect-preview", feature = "released-rust-symbol")
    ))]
    pub(crate) fn released_inspect(
        &self,
        args: &serde_json::Map<String, Value>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        let read = |path: &str| {
            self.0.read_bounded(path, crate::released_symbol::MAX_FILE_BYTES)
        };
        if !connector && args.get("action").and_then(Value::as_str) == Some("symbol") {
            return crate::released_symbol::call_scoped(
                args, self.0.alias(), self.0.paths(), crate::released_read::ordinary, read, true,
            );
        }
        #[cfg(feature = "released-rust-references")]
        if !connector
            && args.get("action").and_then(Value::as_str) == Some(crate::released_references::TRACE)
        {
            return crate::released_references::trace_call(
                args,
                self.0.alias(),
                self.0.paths(),
                crate::released_read::ordinary,
                read,
            );
        }
        #[cfg(feature = "released-rust-references")]
        if !connector
            && matches!(
                args.get("action").and_then(Value::as_str),
                Some(crate::released_references::DEFINITION | crate::released_references::HOVER | crate::released_references::IMPLEMENTATION)
            )
        {
            return crate::released_references::anchored_call(
                args,
                self.0.alias(),
                self.0.paths(),
                crate::released_read::ordinary,
                read,
            );
        }
        crate::released_symbol::dispatch(
            args,
            self.0.alias(),
            self.0.paths(),
            crate::released_read::ordinary,
            read,
        )
    }

    pub(crate) fn list(&self) -> Value {
        let tool = |name, description, path_key, path_schema| {
            let mut props = json!({
                "workspace":{"type":"string"},
                "startLine":{"type":"integer","minimum":1,"maximum":10000000},
                "endLine":{"type":"integer","minimum":1,"maximum":10000000},
                "maxBytes":{"type":"integer","minimum":1000,"maximum":98304}
            });
            props[path_key] = path_schema;
            json!({
                "name":name,"description":description,
                "inputSchema":{"type":"object","properties":props,"required":["workspace",path_key],"additionalProperties":false},
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            })
        };
        let result = json!({"tools":[
            tool(NAME, "Read one explicitly granted UTF-8 fixture file, optionally selecting one inclusive line range.", "path", json!({"type":"string"})),
            tool(BATCH, "Read up to eight explicitly granted UTF-8 files in order. One inclusive line range applies to every file and one byte limit applies to all returned contents. Check skipped and truncated before using the results.", "paths",
                json!({"type":"array","items":{"type":"string"},"minItems":1,"maxItems":MAX_PATHS,"uniqueItems":true})),
            {
                "name":SEARCH,
                "description":"Find case-sensitive literal text in the explicitly granted UTF-8 files. Result limits may leave some files unsearched.",
                "inputSchema":{
                    "type":"object","required":["workspace","pattern"],"additionalProperties":false,
                    "properties":{
                        "workspace":{"type":"string"},
                        "pattern":{"type":"string","minLength":1,"maxLength":MAX_PATTERN,"description":"At most 400 UTF-8 bytes, on one line."},
                        "maxResults":{"type":"integer","minimum":1,"maximum":MAX_MATCHES,"default":20}
                    }
                },
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            },
            {
                "name":SNAPSHOT,
                "description":"List only the exact paths in the current read grant, and identify readable top-level project manifests. Does not scan the workspace.",
                "inputSchema":{
                    "type":"object","required":["workspace"],"additionalProperties":false,
                    "properties":{
                        "workspace":{"type":"string"},"includeFiles":{"type":"boolean","default":false},
                        "maxEntries":{"type":"integer","minimum":1,"maximum":MAX_SNAPSHOT_ENTRIES,"default":32}
                    }
                },
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            },
            {
                "name":EDIT_PLAN,
                "description":"Preview exact replacements on one explicitly granted UTF-8 file. Requires the current read SHA-256. Does not write or return file content.",
                "inputSchema":{
                    "type":"object","required":["workspace","path","expectedSha256","replacements"],"additionalProperties":false,
                    "properties":{
                        "workspace":{"type":"string"},"path":{"type":"string"},
                        "expectedSha256":{"type":"string","pattern":"^[a-f0-9]{64}$"},
                        "replacements":{"type":"array","minItems":1,"maxItems":50,"items":{
                            "type":"object","additionalProperties":false,"required":["oldText","newText"],
                            "properties":{"oldText":{"type":"string","minLength":1},"newText":{"type":"string"},"occurrence":{"type":"integer","minimum":1}}
                        }}
                    }
                },
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            },
            {
                "name":COMPOSE_READS,
                "description":"Run up to four explicit read, batch-read, literal search, or inventory calls in order under the same grant. No code, nested composition, output substitution, execution, or writes.",
                "inputSchema":{
                    "type":"object","required":["workspace","steps"],"additionalProperties":false,
                    "properties":{
                        "workspace":{"type":"string"},"steps":{"type":"array","minItems":1,"maxItems":MAX_COMPOSE_STEPS,
                            "items":{"type":"object","required":["name","arguments"],"additionalProperties":false,
                                "properties":{"name":{"enum":[NAME,BATCH,SEARCH,SNAPSHOT]},"arguments":{"type":"object"}}
                            }}
                    }
                },
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            },
            {
                "name":READ_RANGES,
                "description":"Read ordered inclusive ranges from explicitly granted files. Repeated ranges of the same file share one read snapshot and all ranges share one byte limit.",
                "inputSchema":{
                    "type":"object","required":["workspace","ranges"],"additionalProperties":false,
                    "properties":{
                        "workspace":{"type":"string"},"maxBytes":{"type":"integer","minimum":1000,"maximum":98304},
                        "ranges":{"type":"array","minItems":1,"maxItems":MAX_PATHS,"items":{
                            "type":"object","required":["path"],"additionalProperties":false,
                            "anyOf":[{"required":["startLine"]},{"required":["endLine"]}],
                            "properties":{"path":{"type":"string"},"startLine":{"type":"integer","minimum":1,"maximum":10000000},"endLine":{"type":"integer","minimum":1,"maximum":10000000}}
                        }}
                    }
                },
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            },
            {
                "name":GRANT_TREE,
                "description":"List direct child names from the explicitly granted path list. Does not open or walk any directory or reveal other entries.",
                "inputSchema":{"type":"object","required":["workspace"],"additionalProperties":false,"properties":{
                    "workspace":{"type":"string"},"prefix":{"type":"string","description":"Exact granted relative directory prefix, or empty for root."}
                }},
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
            }
        ]});
        #[cfg(target_os = "linux")]
        {
            let mut result = result;
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::validation_read::tool());
            #[cfg(feature = "inspect-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::inspect_read::tool());
            #[cfg(feature = "inspect-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::symbol_read::tool());
            #[cfg(feature = "inspect-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::source_metadata_read::tool());
            #[cfg(feature = "search-context-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::search_context_read::tool());
            #[cfg(feature = "large-range-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::large_range_read::tool());
            #[cfg(feature = "architecture-scope-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::architecture_scope::tool());
            #[cfg(feature = "typescript-declaration-preview")]
            result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .push(crate::typescript_declaration_preview::tool());
            #[cfg(feature = "edit-recovery-preview")]
            if let Some(edit) = result["tools"]
                .as_array_mut()
                .expect("tool catalog")
                .iter_mut()
                .find(|item| item["name"] == EDIT_PLAN)
            {
                edit["inputSchema"]["properties"]["includeRecovery"] = json!({
                    "const":true,
                    "description":"For one exact replacement, return only bounded match line locations for a current granted file on conflict."
                });
            }
            result
        }
        #[cfg(not(target_os = "linux"))]
        result
    }

    pub(crate) fn call(&self, params: &Value) -> Result<Value, &'static str> {
        let args = params["arguments"].as_object().ok_or(REFUSED)?;
        #[cfg(target_os = "linux")]
        if params["name"].as_str() == Some(SEARCH) {
            return self.search(args);
        }
        #[cfg(target_os = "linux")]
        if params["name"].as_str() == Some(SNAPSHOT) {
            return self.snapshot(args);
        }
        #[cfg(target_os = "linux")]
        if params["name"].as_str() == Some(EDIT_PLAN) {
            return self.preview_edit(args);
        }
        #[cfg(target_os = "linux")]
        if params["name"].as_str() == Some(COMPOSE_READS) {
            return self.compose_reads(args);
        }
        #[cfg(target_os = "linux")]
        if params["name"] == crate::validation_read::NAME {
            return crate::validation_read::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read(path).map_err(|_| REFUSED)
            });
        }
        #[cfg(target_os = "linux")]
        if params["name"].as_str() == Some(READ_RANGES) {
            return self.read_ranges(args);
        }
        #[cfg(all(target_os = "linux", feature = "inspect-preview"))]
        if params["name"] == crate::inspect_read::NAME {
            return crate::inspect_read::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read(path).map_err(|_| REFUSED)
            });
        }
        if params["name"].as_str() == Some(GRANT_TREE) {
            return self.granted_children(args);
        }
        #[cfg(all(target_os = "linux", feature = "inspect-preview"))]
        if params["name"] == crate::symbol_read::NAME {
            return crate::symbol_read::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read(path).map_err(|_| REFUSED)
            });
        }
        #[cfg(all(target_os = "linux", feature = "inspect-preview"))]
        if params["name"] == crate::source_metadata_read::NAME {
            return crate::source_metadata_read::call(args, self.0.alias(), self.0.paths());
        }
        #[cfg(all(target_os = "linux", feature = "search-context-preview"))]
        if params["name"] == crate::search_context_read::NAME {
            return crate::search_context_read::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read_bounded(path, 16 * 1024).map_err(|_| REFUSED)
            });
        }
        #[cfg(all(target_os = "linux", feature = "large-range-preview"))]
        if params["name"] == crate::large_range_read::NAME {
            return crate::large_range_read::call(
                args,
                self.0.alias(),
                self.0.paths(),
                |path, window| {
                    self.0.with_stable_read(path,
                        crate::large_range_read::MAX_FILE_BYTES,
                        |reader, len| {
                            crate::large_range_read::scan(reader, len, window)
                                .map_err(std::io::Error::other)
                        },
                    )
                    .map_err(|_| REFUSED)
                },
            );
        }
        #[cfg(all(target_os = "linux", feature = "architecture-scope-preview"))]
        if params["name"] == crate::architecture_scope::NAME {
            return crate::architecture_scope::call(args, self.0.alias(), self.0.paths(), |path| {
                self.0.read_bounded(path,
                    crate::architecture_scope::MAX_MANIFEST_BYTES,
                )
                .map_err(|_| REFUSED)
            });
        }
        #[cfg(all(target_os = "linux", feature = "typescript-declaration-preview"))]
        if params["name"] == crate::typescript_declaration_preview::NAME {
            return crate::typescript_declaration_preview::call(
                args,
                self.0.alias(),
                self.0.paths(),
                |path| {
                    self.0.read_bounded(path,
                        crate::typescript_declaration_preview::MAX_FILE_BYTES,
                    )
                    .map_err(|_| REFUSED)
                },
            );
        }
        let (batch, path_key) = match params["name"].as_str() {
            Some(NAME) => (false, "path"),
            Some(BATCH) => (true, "paths"),
            _ => return Err(REFUSED),
        };
        if args.keys().any(|key| {
            key != path_key
                && !matches!(
                    key.as_str(),
                    "workspace" | "startLine" | "endLine" | "maxBytes"
                )
        }) || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let raw = args.get(path_key).ok_or(REFUSED)?;
        let paths = if batch {
            let paths = raw
                .as_array()
                .filter(|p| (1..=MAX_PATHS).contains(&p.len()))
                .ok_or(REFUSED)?;
            paths
                .iter()
                .map(|value| value.as_str().ok_or(REFUSED))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![raw.as_str().ok_or(REFUSED)?]
        };
        let mut seen = std::collections::BTreeSet::new();
        // Validate the complete batch before accessing any paths on disk.
        if paths
            .iter()
            .any(|path| !self.0.paths().contains(*path) || !seen.insert(*path))
        {
            return Err(REFUSED);
        }
        #[cfg(target_os = "linux")]
        {
            let number = |key, min, max| {
                args.get(key)
                    .map(|value| {
                        value
                            .as_u64()
                            .filter(|v| (min..=max).contains(v))
                            .ok_or(REFUSED)
                    })
                    .transpose()
            };
            let start = number("startLine", 1, 10_000_000)?;
            let end = number("endLine", 1, 10_000_000)?;
            if matches!((start, end), (Some(start), Some(end)) if end < start) {
                return Err(REFUSED);
            }
            let max = number("maxBytes", 1000, MAX_BYTES)?.unwrap_or(MAX_BYTES) as usize;
            if !batch {
                let (item, _, _) = self.read_item(paths[0], start, end, max)?;
                return Ok(
                    json!({"content":[{"type":"text","text":item["content"]}],"structuredContent":item,"isError":false}),
                );
            }

            let requested = paths.len();
            let mut remaining = max;
            let mut items = Vec::new();
            let mut skipped = Vec::new();
            let mut truncated = false;
            for path in paths {
                if remaining == 0 {
                    skipped.push(json!({"path":path,"reason":"byteBudgetExhausted"}));
                    truncated = true;
                    continue;
                }
                match self.read_item(path, start, end, remaining) {
                    Ok((item, returned, clipped)) => {
                        remaining -= returned;
                        truncated |= clipped;
                        items.push(item);
                    }
                    Err(_) => skipped.push(json!({"path":path,"reason":"unavailable"})),
                }
            }
            let returned = items.len();
            let ok = returned != 0;
            let mut result = json!({
                "ok":ok,"items":items,"skipped":skipped,"requestedCount":requested,
                "returnedCount":returned,"returnedBytes":max-remaining,"truncated":truncated
            });
            let summary = if ok {
                result["partial"] = json!(returned != requested);
                format!(
                    "Read {returned} of {requested} files. See structured results for file content."
                )
            } else {
                let reason = "None of the requested paths could be read.";
                result["error"] = json!(reason);
                reason.into()
            };
            Ok(
                json!({"content":[{"type":"text","text":summary}],"structuredContent":result,"isError":!ok}),
            )
        }
        #[cfg(not(target_os = "linux"))]
        Err(REFUSED)
    }

    fn granted_children(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        let valid_keys = args
            .keys()
            .all(|key| matches!(key.as_str(), "workspace" | "prefix"));
        if !valid_keys || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let prefix = match args.get("prefix") {
            Some(value) => value.as_str().filter(|s| s.len() <= 4096).ok_or(REFUSED)?,
            None => "",
        };
        let exact = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        let mut children = std::collections::BTreeMap::new();
        for path in self.0.paths() {
            let Some(rest) = path.strip_prefix(&exact) else {
                continue;
            };
            let (name, descendant) = rest
                .split_once('/')
                .map_or((rest, false), |(name, _)| (name, true));
            let item = children.entry(name).or_insert((false, false));
            // When users have granted both a path and an impossible physical
            // descendant report grant metadata, not a guess about filesystem type.
            if descendant {
                item.1 = true;
            } else {
                item.0 = true;
            }
        }
        if children.is_empty() && !prefix.is_empty() {
            return Err(REFUSED);
        }
        let total = children.len();
        let entries:Vec<_> = children.into_iter().take(48).map(|(name,(file,branch))|
            json!({"name":name,"grantedFile":file,"grantedDescendants":branch})).collect();
        let count = entries.len();
        Ok(json!({
            "content":[{"type":"text","text":format!("{count} direct entries in the granted path list. No directory was opened.")}],
            "isError":false,"structuredContent":{"workspace":self.0.alias(),"prefix":prefix,"entries":entries,"count":count,"total":total,"truncated":count<total,"enumeratedFilesystem":false}
        }))
    }

    #[cfg(target_os = "linux")]
    fn read_ranges(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        use std::collections::BTreeMap;
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "workspace" | "ranges" | "maxBytes"))
            || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let max = bounded_integer(args, "maxBytes", 1000, MAX_BYTES)?.unwrap_or(MAX_BYTES) as usize;
        let ranges = args
            .get("ranges")
            .and_then(Value::as_array)
            .filter(|p| (1..=MAX_PATHS).contains(&p.len()))
            .ok_or(REFUSED)?;
        let mut validated = Vec::with_capacity(ranges.len());
        for candidate in ranges {
            let request = candidate.as_object().ok_or(REFUSED)?;
            if request
                .keys()
                .any(|key| !matches!(key.as_str(), "path" | "startLine" | "endLine"))
            {
                return Err(REFUSED);
            }
            let path = request
                .get("path")
                .and_then(Value::as_str)
                .filter(|p| self.0.paths().contains(*p))
                .ok_or(REFUSED)?;
            let start = bounded_integer(request, "startLine", 1, 10_000_000)?;
            let end = bounded_integer(request, "endLine", 1, 10_000_000)?;
            if (start.is_none() && end.is_none())
                || matches!((start,end), (Some(start),Some(end)) if end < start)
            {
                return Err(REFUSED);
            }
            validated.push((path, start, end));
        }
        let mut cache = BTreeMap::new();
        let mut remaining = max;
        let mut items = Vec::new();
        let mut skipped = Vec::new();
        let mut truncated = false;
        for (index, (path, start, end)) in validated.into_iter().enumerate() {
            if remaining == 0 {
                skipped
                    .push(json!({"path":path,"rangeIndex":index+1,"reason":"byteBudgetExhausted"}));
                truncated = true;
                continue;
            }
            // The map caches failures as well as successful reads for consistent same-call ranges.
            let bytes = cache
                .entry(path)
                .or_insert_with(|| self.0.read(path).map_err(|_| REFUSED));
            match bytes
                .as_ref()
                .map_err(|_| REFUSED)
                .and_then(|bytes| relai_read_action::render_read_item(bytes, path, start, end, remaining, relai_read_action::ReadHint::Preview))
            {
                Ok((mut item, size, clipped)) => {
                    remaining -= size;
                    truncated |= clipped;
                    item["rangeIndex"] = json!(index + 1);
                    items.push(item);
                }
                Err(_) => {
                    skipped.push(json!({"path":path,"rangeIndex":index+1,"reason":"unavailable"}))
                }
            }
        }
        let ok = !items.is_empty();
        let count = items.len();
        let mut result = json!({
            "ok":ok,"workspace":self.0.alias(),"items":items,"skipped":skipped,
            "requestedCount":ranges.len(),"returnedCount":count,"returnedBytes":max-remaining,"truncated":truncated
        });
        if ok {
            result["partial"] = json!(count != ranges.len());
        } else {
            result["error"] = json!("None of the requested ranges could be read.");
        }
        Ok(
            json!({"content":[{"type":"text","text":format!("Read {count} of {} granted ranges.",ranges.len())}],"structuredContent":result,"isError":!ok}),
        )
    }

    #[cfg(target_os = "linux")]
    fn compose_reads(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        const COMBINED_RESULT_BYTES: usize = 640 * 1024;
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "workspace" | "steps"))
            || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let steps = args
            .get("steps")
            .and_then(Value::as_array)
            .filter(|steps| (1..=MAX_COMPOSE_STEPS).contains(&steps.len()))
            .ok_or(REFUSED)?;
        let mut requests = Vec::with_capacity(steps.len());
        for step in steps {
            let spec = step.as_object().filter(|s| s.len() == 2).ok_or(REFUSED)?;
            let name = spec
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| matches!(*s, NAME | BATCH | SEARCH | SNAPSHOT))
                .ok_or(REFUSED)?;
            let mut arguments = spec
                .get("arguments")
                .and_then(Value::as_object)
                .ok_or(REFUSED)?
                .clone();
            if arguments.contains_key("workspace") {
                return Err(REFUSED);
            }
            let explicitly_granted = |p: &Value| p.as_str().is_some_and(|p| self.0.paths().contains(p));
            match name {
                NAME if !arguments.get("path").is_some_and(explicitly_granted) => {
                    return Err(REFUSED);
                }
                BATCH
                    if !arguments
                        .get("paths")
                        .and_then(Value::as_array)
                        .is_some_and(|p| {
                            (1..=MAX_PATHS).contains(&p.len()) && p.iter().all(explicitly_granted)
                        }) =>
                {
                    return Err(REFUSED);
                }
                _ => {}
            }
            arguments.insert("workspace".into(), json!(self.0.alias()));
            requests.push((name, json!({"name":name,"arguments":arguments})));
        }
        let mut results = Vec::with_capacity(requests.len());
        let mut remaining = COMBINED_RESULT_BYTES;
        let mut succeeded = 0;
        let mut limit_hit = false;
        for (idx, (name, request)) in requests.iter().enumerate() {
            if limit_hit {
                results.push(json!({"step":idx+1,"name":name,"outcome":"resultBudgetExhausted"}));
                continue;
            }
            match self.call(request) {
                Ok(mut result) => {
                    let ok = result["isError"] == false;
                    let payload = result["structuredContent"].take();
                    let item = json!({"step":idx+1,"name":name,"outcome":if ok {"complete"} else {"unavailable"},"result":payload});
                    let size = serde_json::to_vec(&item).map_err(|_| REFUSED)?.len();
                    if size > remaining {
                        limit_hit = true;
                        results.push(
                            json!({"step":idx+1,"name":name,"outcome":"resultBudgetExhausted"}),
                        );
                    } else {
                        remaining -= size;
                        succeeded += usize::from(ok);
                        results.push(item);
                    }
                }
                Err(_) => {
                    results.push(json!({"step":idx+1,"name":name,"outcome":"deniedOrUnavailable"}))
                }
            }
        }
        Ok(json!({
            "content":[{"type":"text","text":format!("Completed {succeeded} of {} scoped read steps.",requests.len())}],"isError":succeeded==0,
            "structuredContent":{"workspace":self.0.alias(),"completed":succeeded,"requested":requests.len(),"partial":succeeded!=requests.len(),"resultBudgetExhausted":limit_hit,"steps":results}
        }))
    }

    #[cfg(target_os = "linux")]
    fn preview_edit(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        if args.keys().any(|key| {
            !(matches!(
                key.as_str(),
                "workspace" | "path" | "expectedSha256" | "replacements"
            ) || (cfg!(feature = "edit-recovery-preview") && key == "includeRecovery"))
        }) || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| self.0.paths().contains(*p))
            .ok_or(REFUSED)?;
        let wanted = args
            .get("expectedSha256")
            .and_then(Value::as_str)
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or(REFUSED)?;
        let operations = args
            .get("replacements")
            .and_then(Value::as_array)
            .filter(|items| (1..=50).contains(&items.len()))
            .ok_or(REFUSED)?;
        #[cfg(feature = "edit-recovery-preview")]
        let recovery = match args.get("includeRecovery") {
            None => None,
            Some(Value::Bool(true)) if crate::edit_recovery::eligible_path(path) => Some(
                crate::edit_recovery::RecoveryRequest::parse(&args["replacements"])?,
            ),
            Some(_) => return Err(REFUSED),
        };
        let bytes = self.0.read(path).map_err(|_| REFUSED)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
        #[cfg(feature = "edit-recovery-preview")]
        if let Some(recovery) = recovery {
            return recovery.complete(text, wanted, self.0.alias(), path);
        }
        let plan = json!({"content":text,"expectedSha256":wanted,"replacements":operations});
        let (mut receipt, _) = crate::edit_plan::plan(&plan)?;
        receipt["path"] = json!(path);
        receipt["workspace"] = json!(self.0.alias());
        Ok(
            json!({"content":[{"type":"text","text":"Replacement preview only. No file changed."}],"structuredContent":receipt,"isError":false}),
        )
    }

    #[cfg(target_os = "linux")]
    fn snapshot(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "workspace" | "includeFiles" | "maxEntries"))
            || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let include_files = args
            .get("includeFiles")
            .map(Value::as_bool)
            .unwrap_or(Some(false))
            .ok_or(REFUSED)?;
        let limit = args
            .get("maxEntries")
            .map(Value::as_u64)
            .unwrap_or(Some(MAX_SNAPSHOT_ENTRIES as u64))
            .filter(|n| (1..=MAX_SNAPSHOT_ENTRIES as u64).contains(n))
            .ok_or(REFUSED)? as usize;
        let mut checked = 0;
        let mut skipped = 0;
        let mut files = Vec::new();
        let mut manifests = Vec::new();
        for path in self.0.paths().iter().take(limit) {
            checked += 1;
            let Ok(bytes) = self.0.read(path) else {
                skipped += 1;
                continue;
            };
            if std::str::from_utf8(&bytes).is_err() || bytes.contains(&0) {
                skipped += 1;
                continue;
            }
            files.push(path);
            if MANIFESTS.contains(&path.as_str()) {
                manifests.push(path.as_str());
            }
        }
        manifests.sort_by_key(|name| MANIFESTS.iter().position(|item| item == name));
        let hints: Vec<_> = [
            (&["package.json"][..], "Node/JavaScript/TypeScript project"),
            (&["pyproject.toml", "requirements.txt"], "Python project"),
            (&["Cargo.toml"], "Rust project"),
            (&["go.mod"], "Go project"),
            (&["pubspec.yaml"], "Flutter/Dart project"),
        ]
        .iter()
        .filter_map(|(names, hint)| names.iter().any(|n| manifests.contains(n)).then_some(*hint))
        .collect();
        let count = files.len();
        let mut result = json!({
            "ok":true,"workspace":self.0.alias(),"coverage":"explicitFileGrant",
            "fileCount":count,"checkedCount":checked,"unavailableFiles":skipped,
            "grantedFiles":self.0.paths().len(),"effectiveMaxEntries":limit,"truncated":checked<self.0.paths().len(),
            "manifests":manifests,"hints":hints
        });
        if include_files {
            result["files"] = json!(files);
        }
        Ok(
            json!({"content":[{"type":"text","text":format!("Inspected {checked} granted paths. {count} readable text files.")}],"structuredContent":result,"isError":false}),
        )
    }

    #[cfg(target_os = "linux")]
    fn search(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "workspace" | "pattern" | "maxResults"))
            || args.get("workspace").and_then(Value::as_str) != Some(self.0.alias())
        {
            return Err(REFUSED);
        }
        let pattern = args
            .get("pattern")
            .and_then(Value::as_str)
            .filter(|p| {
                p.len() <= MAX_PATTERN && !p.trim().is_empty() && !p.contains(['\0', '\r', '\n'])
            })
            .ok_or(REFUSED)?;
        let limit = match args.get("maxResults") {
            None => 20,
            Some(limit) => limit
                .as_u64()
                .filter(|n| (1..=MAX_MATCHES as u64).contains(n))
                .ok_or(REFUSED)? as usize,
        };
        let mut matches = Vec::with_capacity(limit);
        let mut unavailable = 0;
        let mut scanned = 0;
        let mut limit_hit = false;
        'files: for path in self.0.paths() {
            let Ok(bytes) = self.0.read(path) else {
                unavailable += 1;
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                unavailable += 1;
                continue;
            };
            if text.contains('\0') {
                unavailable += 1;
                continue;
            }
            scanned += 1;
            for (i, line) in text.lines().enumerate() {
                if !line.contains(pattern) {
                    continue;
                }
                if matches.len() == limit {
                    limit_hit = true;
                    break 'files;
                }
                // At most 400 Unicode scalar values, and no changed UTF-8 bytes.
                let excerpt_end = line
                    .char_indices()
                    .nth(400)
                    .map_or(line.len(), |(idx, _)| idx);
                let mut hit = json!({"path":path,"line":i+1,"text":&line[..excerpt_end]});
                if excerpt_end != line.len() {
                    hit["textTruncated"] = json!(true);
                }
                matches.push(hit);
            }
        }
        let ok = scanned != 0;
        let count = matches.len();
        let mut result = json!({
            "ok":ok,"workspace":self.0.alias(),"matches":matches,
            "matchCount":count+usize::from(limit_hit),
            "truncated":limit_hit || unavailable != 0,
            "limitReached":limit_hit,
            "scannedFiles":scanned,"unavailableFiles":unavailable,"grantedFiles":self.0.paths().len()
        });
        let summary = if ok {
            format!("Found {count} matching lines. See structured results and coverage.")
        } else {
            let reason = "None of the granted files could be searched.";
            result["error"] = json!(reason);
            reason.into()
        };
        Ok(
            json!({"content":[{"type":"text","text":summary}],"structuredContent":result,"isError":!ok}),
        )
    }

    #[cfg(target_os = "linux")]
    fn read_item(
        &self,
        path: &str,
        start: Option<u64>,
        end: Option<u64>,
        max: usize,
    ) -> Result<(Value, usize, bool), &'static str> {
        let bytes = self.0.read(path).map_err(|_| REFUSED)?;
        relai_read_action::render_read_item(&bytes, path, start, end, max, relai_read_action::ReadHint::Preview)
    }
}

#[cfg(target_os = "linux")]
fn bounded_integer(
    args: &serde_json::Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
) -> Result<Option<u64>, &'static str> {
    args.get(key)
        .map(|value| {
            value
                .as_u64()
                .filter(|v| (min..=max).contains(v))
                .ok_or(REFUSED)
        })
        .transpose()
}

#[cfg(all(test, target_os = "linux"))]
mod configured_read_workspace_tests {
    use super::*;

    #[test]
    fn path_duplicates_disable_path_spelling_but_never_the_issued_alias() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("owned.txt"), "one configured workspace").unwrap();
        let cfg = json!({"workspaces":{
            "owner":{"path":folder.path()},
            "alias-of-same-root":{"path":folder.path()}
        }});
        let grant = ReadGrant::new_for_local_mcp(&cfg,"owner",vec!["owned.txt".into()],vec![]).unwrap();
        for workspace in [json!(folder.path()),json!("alias-of-same-root")] {
            let request = json!({"workspace":workspace,"paths":["owned.txt"]});
            assert!(grant.released_read(request.as_object().unwrap(), true).is_err());
        }
        let request = json!({"workspace":"owner","paths":["owned.txt"]});
        assert_eq!(grant.released_read(request.as_object().unwrap(), true).unwrap()["structuredContent"]["workspace"], "owner");
    }
}
