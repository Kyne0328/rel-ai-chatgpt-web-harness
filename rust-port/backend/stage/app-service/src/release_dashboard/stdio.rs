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
    if let Some((source, copy)) = work_paths {
        return relai_mcp::work::serve_stdio(path, source, copy);
    }
    let (cfg, grant) = load_config_and_read_grant(path)?;
    let mut files = mcp::StdioFileResources::new(grant.as_ref());
    relai_mcp::frames::serve_json(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        true,
        |message| files.dispatch(message, &cfg),
    )
}
