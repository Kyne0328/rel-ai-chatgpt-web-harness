//! Embedded host adapts its independent Work attachment to canonical stdio.
use relai_rust::{mcp, repo_read::ReadGrant};
use serde_json::Value;
use std::{io, path::Path};

pub fn load_config_and_read_grant(
    path: &Path,
) -> Result<(Value, Option<ReadGrant>), Box<dyn std::error::Error>> {
    let (cfg, exact) = relai_mcp::owner::load_config_and_read_grant(path)?;
    Ok((cfg, exact.map(ReadGrant::from_owner_grant)))
}

pub fn run(
    path: &Path,
    work_paths: Option<(&Path, &Path)>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (cfg, grant) = load_config_and_read_grant(path)?;
    let mut work = if let Some((source, destination)) = work_paths {
        if grant.is_some() {
            return Err("Work-only stdio cannot use a file read grant.".into());
        }
        let copy = relai_rust::released_work_session::OwnedWorkCopy::create_from_closed(
            source,
            destination,
        )
        .map_err(|fault| fault.code())?;
        Some(
            relai_rust::released_work_session::StdioWork::attach(&copy)
                .map_err(|fault| fault.code())?,
        )
    } else {
        None
    };
    // Coincident transport metadata cannot grant this capability: it lives
    // only on the owner-selected file-grant stdio loop, never an HTTP grant.
    let mut file_resources = mcp::StdioFileResources::new(grant.as_ref());
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let ordinary = work.is_none();
    relai_mcp::frames::serve_json(&mut input, &mut output, ordinary, |message| match &mut work {
        Some(work) => mcp::dispatch_work_stdio(message, work),
        None => file_resources.dispatch(message, &cfg),
    })
}
