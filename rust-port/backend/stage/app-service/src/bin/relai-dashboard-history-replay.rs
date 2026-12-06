//! Offline differential fixture bridge. This is not the Dashboard HTTP route.
#[cfg(unix)]
fn main() -> Result<(), &'static str> {
    use relai_rust::dashboard_history::DashboardHistory;
    use std::{
        io::{self, BufRead},
        path::Path,
    };
    let mut args = std::env::args_os().skip(1);
    let root = args.next().ok_or("owned replay directory required")?;
    let root = Path::new(&root);
    if args.next().is_some()
        || !root
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("relai-released-dashboard-copy-"))
        || root.parent() != Some(Path::new("/tmp"))
    {
        return Err("owned replay directory required");
    }
    let history = DashboardHistory::open_closed_state_dir(root)?;
    for line in io::stdin().lock().lines().take(80) {
        let line = line.map_err(|_| "invalid fixture request")?;
        if line.len() > 16384 {
            return Err("invalid fixture request");
        }
        let (path, query) = line
            .split_once('?')
            .map_or((line.as_str(), None), |(p, q)| (p, Some(q)));
        let (status, body) = history.get(path, query).ok_or("invalid fixture route")?;
        println!("{}", serde_json::json!({"status":status,"body":body}));
    }
    Ok(())
}
#[cfg(not(unix))]
fn main() {
    std::process::exit(1);
}
