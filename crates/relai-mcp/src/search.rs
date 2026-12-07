//! Canonical MCP text Search over exact primary file grants. No directory
//! scan, index, shell, secondary scope or symbol parser is implicit here.
pub use crate::released_search::{NAME, REFUSED, literal_file_selector};
use relai_read_action::ReadGrant;
use serde_json::{Value, json};

/// The embedded application owns its independent, feature-gated symbol parser
/// for this explicit action. It is never a fallback for ordinary text Search.
pub const SYMBOL_EXTENSION_ACTION: &str = "semantic";

pub fn tool(grant: &ReadGrant, connector: bool) -> Value {
    let base = crate::released_search::tool();
    let base = if let Some(path) = single_context_path(grant).filter(|_| !connector) {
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
                scoped,
                crate::released_search_context::single_context_omit_available(path),
            )
        } else {
            scoped
        }
    } else if !connector && crate::released_search_batch::multi_available(grant.paths()) {
        let compact = crate::released_search_batch::tool(base, true);
        let compact = if grant.paths().len() == 2 {
            crate::released_search_batch::exact_pair_tool(compact)
        } else {
            compact
        };
        if crate::released_search_context::multi_available(grant.paths()) {
            crate::released_search_context::multi_tool(compact, grant.paths().len() == 2)
        } else {
            compact
        }
    } else {
        base
    };
    base
}

fn single_context_path(grant: &ReadGrant) -> Option<&str> {
    let path = grant.paths().first()?;
    (grant.paths().len() == 1
        && path.len() <= 256
        && crate::released_search::literal_file_selector(path)
        && relai_read_action::ordinary(path))
    .then_some(path)
}

pub fn call(
    grant: &ReadGrant,
    args: &serde_json::Map<String, Value>,
    connector: bool,
) -> Result<Value, &'static str> {
    use crate::{released_search, released_search_casefold};
    if args.contains_key("queries") {
        if connector {
            return Err(released_search::REFUSED);
        }
        let mode = args.get("mode").and_then(Value::as_str);
        if !args.contains_key("mode") || matches!(mode, Some("context" | "auto")) {
            use crate::released_search_context as context;
            let path = single_context_path(grant)
                .or_else(|| {
                    if !args.contains_key("mode") || mode == Some("context") {
                        context::exact_pair_batch_path(args, grant.paths())
                    } else {
                        None
                    }
                })
                .ok_or(released_search::REFUSED)?;
            return context::call_two_query_context(args, grant.alias(), path, || {
                grant.with_stable_read(path, context::MAX_FILE_BYTES, |reader, len| {
                    let mut bytes = vec![0; len as usize];
                    reader.read_exact(&mut bytes)?;
                    Ok(bytes)
                })
            });
        }
        use crate::released_search_batch as batch;
        return batch::call(args, grant.alias(), grant.paths(), |path, remaining| {
            let ceiling = (*remaining).min(batch::MAX_FILE_BYTES);
            grant.with_stable_read(path, ceiling, |reader, len| {
                *remaining = remaining
                    .checked_sub(len)
                    .ok_or_else(|| std::io::Error::other("Granted batch search budget exceeded"))?;
                let mut bytes = vec![0; len as usize];
                reader.read_exact(&mut bytes)?;
                Ok(bytes)
            })
        });
    }
    use crate::released_search_context as context;
    let explicit_context = args.get("mode").and_then(Value::as_str) == Some("context");
    let exact_ascii_context = !connector
        && ((explicit_context
            && single_context_path(grant).is_some_and(context::single_auto_available))
            || context::multi_ascii_context(args, grant.paths()));
    if (explicit_context
        || (!connector
            && context::inferred_context_request(args)
            && (single_context_path(grant).is_some_and(context::single_auto_available)
                || context::multi_inferred(args, grant.paths())))
        || (!connector
            && context::auto_request(args)
            && (context::multi_available(grant.paths())
                || single_context_path(grant).is_some_and(context::single_auto_available))))
        && (args.get("ignoreCase") != Some(&Value::Bool(true)) || exact_ascii_context)
    {
        if connector {
            return Err(released_search::REFUSED);
        }
        if context::multi_available(grant.paths()) {
            return context::call_multiple(
                args,
                grant.alias(),
                grant.paths(),
                |path, remaining| {
                    let ceiling = (*remaining).min(context::MAX_FILE_BYTES);
                    grant.with_stable_read(path, ceiling, |reader, len| {
                        *remaining = remaining.checked_sub(len).ok_or_else(|| {
                            std::io::Error::other("Granted context search budget exceeded")
                        })?;
                        let mut bytes = vec![0; len as usize];
                        reader.read_exact(&mut bytes)?;
                        Ok(bytes)
                    })
                },
            );
        }
        let path = single_context_path(grant).ok_or(released_search::REFUSED)?;
        return crate::released_search_context::call(args, grant.alias(), path, || {
            grant.with_stable_read(
                path,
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
        grant.with_stable_read(path, ceiling, |reader, len| {
            *remaining = remaining
                .checked_sub(len)
                .ok_or_else(|| std::io::Error::other("Granted search budget exceeded"))?;
            let mut bytes = vec![0; len as usize];
            reader.read_exact(&mut bytes)?;
            Ok(bytes)
        })
    };
    let allow_compact_tab = !connector
        && grant.paths().len() == 2
        && crate::released_search_batch::multi_available(grant.paths())
        && grant
            .paths()
            .iter()
            .all(|path| crate::released_search_batch::portable(path));
    let perform = |request: &serde_json::Map<String, Value>, paths: &_| {
        let literal_tab = allow_compact_tab
            && request
                .get("pattern")
                .and_then(Value::as_str)
                .is_some_and(|term| term.contains('\t'));
        if request.get("ignoreCase") == Some(&Value::Bool(true)) {
            if literal_tab {
                released_search_casefold::call_with_tabs(
                    request,
                    grant.alias(),
                    paths,
                    relai_read_action::ordinary,
                    read,
                )
            } else {
                released_search_casefold::call(
                    request,
                    grant.alias(),
                    paths,
                    relai_read_action::ordinary,
                    read,
                )
            }
        } else if literal_tab {
            released_search::call_with_tabs(
                request,
                grant.alias(),
                paths,
                relai_read_action::ordinary,
                read,
            )
        } else {
            released_search::call(
                request,
                grant.alias(),
                paths,
                relai_read_action::ordinary,
                read,
            )
        }
    };
    let Some(selector) = args.get("glob") else {
        return perform(args, grant.paths());
    };
    // Narrow the original grant only. No returned or filesystem-derived
    // names are used to resolve the request; the existing held root and
    // stable descriptor reader remain its only authority.
    let selector = selector
        .as_str()
        .filter(|_| args.get("workspace").and_then(Value::as_str) == Some(grant.alias()))
        .ok_or(released_search::REFUSED)?;
    let path = if released_search::literal_file_selector(selector)
        && grant.paths().contains(selector)
        && relai_read_action::ordinary(selector)
    {
        selector
    } else if !connector && args.get("mode").and_then(Value::as_str) == Some("compact") {
        crate::released_search_batch::select_folder(grant.paths(), selector)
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
