//! Exact, startup-selected retained index and diff. The HTTP layer authorizes
//! its Dashboard cookie before invoking this single passive capability.
use super::{DashboardHistory, Result, committed_diff_dto as dto, committed_selected_row};
use serde_json::{Value,json};
use std::{collections::BTreeMap, sync::Arc};
use crate::normal_config::ConfigLocation;

pub const FILES: &str = "/api/tasks/files";
pub const DIFF: &str = "/api/tasks/diff";
const UNAVAILABLE: &str = "The selected retained Changes evidence is unavailable.";

pub struct CommittedSelection {
    pub task: String,
    pub workspace: String,
    pub owner: String,
    pub file: String,
    pub second_file: Option<String>,
    pub head: String,
}

struct ReplyPair {
    index: Value,
    diffs: BTreeMap<String, Value>,
}

#[derive(Clone)]
pub struct DashboardCommittedDiff {
    selected: Arc<CommittedSelection>,
    history: DashboardHistory,
    replies: Arc<ReplyPair>,
    admission: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl DashboardCommittedDiff {
    // Only root-owned scope acquisition may create this lane. Never accept a
    // JSON witness, filename argument or unverified bytes from a web request.
    pub fn capture(
        history: &DashboardHistory,
        selected: CommittedSelection,
        location: &ConfigLocation,
        loaded: &Value,
    ) -> Result<Self> {
        Self::build(history, selected, location, loaded)
    }

    fn granted_row(history:&DashboardHistory,s:&CommittedSelection)->Result<committed_selected_row::RetainedRow>{
        let db=history.open()?;
        let read=db.unchecked_transaction().map_err(|_|UNAVAILABLE)?;
        let row=committed_selected_row::verified_candidate(&read,&s.task,&s.workspace,&s.owner,&s.file,s.second_file.as_deref(),&s.head)
            .map_err(|_|UNAVAILABLE)?.ok_or(UNAVAILABLE)?;
        drop(read);drop(db);
        if !history.still_closed(){return Err(UNAVAILABLE);}
        Ok(row)
    }

    /// Exact original endpoints; never a generic historical file API. Query
    /// bounds and selection are established before checking the seal.
    pub fn get(&self, route:&str, query:Option<&str>)->Option<(u16,Value)>{
        let diff=match route{FILES=>false, DIFF=>true, _=>return None};
        let leaf = match accept(query, &self.selected, diff) {
            Ok(leaf) => leaf,
            Err(message) => return Some((400, json!({"ok":false,"error":message}))),
        };
        if !self.history.still_closed() || !(self.admission)() {
            return Some((400,json!({"ok":false,"error":UNAVAILABLE})));
        }
        let response = match leaf.as_deref() {
            None => &self.replies.index,
            Some(path) => match self.replies.diffs.get(path) {
                Some(value) => value,
                None => return Some((400, json!({"ok":false,"error":UNAVAILABLE}))),
            },
        };
        Some((200,response.clone()))
    }
}

fn accept(query:Option<&str>, selected:&CommittedSelection, diff:bool)->std::result::Result<Option<String>,&'static str>{
    const INVALID:&str="The Changes request is invalid.";
    let raw=query.unwrap_or_default();
    if raw.len()>1024 || raw.as_bytes().iter().enumerate().any(|(i,b)|{
        *b==b'%' && !raw.as_bytes().get(i+1..i+3).is_some_and(|digits|digits.iter().all(u8::is_ascii_hexdigit))
    }){
        return Err(INVALID);
    }
    let mut requested_task=None;
    let mut requested_file=None;
    for (key,value) in url::form_urlencoded::parse(raw.as_bytes()){
        match (key.as_ref(),diff){
            ("task",_) if requested_task.is_none()=>requested_task=Some(value),
            ("file",true) if requested_file.is_none()=>requested_file=Some(value),
            _=>return Err(INVALID),
        }
    }
    if requested_task.as_deref().is_none_or(str::is_empty) || (diff && requested_file.as_deref().is_none_or(str::is_empty)){
        return Err(if diff{"task and file are required."}else{"task is required."});
    }
    if requested_task.as_deref()!=Some(&selected.task) {return Err("The selected Rel.AI task no longer exists.");}
    if diff && requested_file.as_deref()!=Some(&selected.file)
        && requested_file.as_deref()!=selected.second_file.as_deref() {
        return Err("The selected file is not recorded as a change for this task.");
    }
    Ok(requested_file.map(|name| name.into_owned()))
}

impl DashboardCommittedDiff {
    fn build(history:&DashboardHistory,s:CommittedSelection,location:&ConfigLocation,loaded:&Value)->Result<Self>{
        use rustix::fs::{self,Mode,OFlags as O};
        use sha2::{Digest,Sha256};
        use std::{os::unix::fs::MetadataExt, path::Path};
        use super::{retained_git_scope as git,retained_objects as objects};

        const CLOSED:&str="Invalid or unsupported closed retained Diff selection.";
        let row=Self::granted_row(history,&s)?;
        let root=loaded.get("workspaces").and_then(|w|w.get(&s.workspace))
            .and_then(|w|w.get("path")).and_then(Value::as_str)
            .map(Path::new).ok_or(CLOSED)?;
        // Never use a configured project containing the active profile,
        // closed History, or config directory as historical object authority.
        let active=location.state_dir(loaded);
        let config_parent=location.config_path().parent().ok_or(CLOSED)?;
        let separate=|other:&Path| {
            other.is_absolute()
                && other.canonicalize().ok().as_deref()==Some(other)
                && !root.starts_with(other)
                && !other.starts_with(root)
        };
        if !separate(&active) || !separate(config_parent) || !separate(&history.directory) {
            return Err(CLOSED);
        }
        let mut leaves = vec![s.file.as_str()];
        leaves.extend(s.second_file.as_deref());
        let policies = leaves.iter().map(|leaf| {
            location.retained_diff_scope(loaded, &s.workspace, root, leaf).ok_or(CLOSED)
        }).collect::<Result<Vec<_>>>()?;
        let (proofs,git)=policies[0].read_current(&s.workspace,root,&s.file,|root_file|{
            let meta=root_file.metadata().ok()?;
            let git_dir=fs::openat(root_file, ".git", O::RDONLY|O::DIRECTORY|O::NOFOLLOW|O::CLOEXEC,Mode::empty()).ok()?;
            let git_meta=std::fs::File::from(git_dir).metadata().ok()?;
            // Scope capsule authenticated the exact default collection policy.
            // The Git provider also checks the selected leaf denylist, directory
            // identities and locally stored policy/attributes are absent.
            let layout=git::Policy{include_roots:&[],exclude_paths:&[],exclude_names:&[]};
            let mut stack=git::capture_configured(root,&s.head,&leaves,
                (meta.dev(),meta.ino()),(git_meta.dev(),git_meta.ino()),layout).ok()?;
            let added = stack.single_added_leaf_candidate();
            let model=objects::prove(&s.head,&leaves,added,|oid|stack.get(oid)).ok()?;
            let gate=stack.finish().ok()?;
            Some((model,gate))
        }).ok_or(CLOSED)?;
        if !history.still_closed() || !git.still_current()
            || policies.iter().any(|policy| !policy.still_current()) {
            return Err(CLOSED);
        }
        let mut index = None;
        let mut changed_statuses = serde_json::Map::new();
        let mut diffs = BTreeMap::new();
        for (proof, leaf) in proofs.iter().zip(leaves.iter().copied()) {
        // This opaque pairing key is minted from already-proven setup, not
        // served as an HTTP input, log value, or later authorization proof.
        let tok=format!("{:x}",Sha256::digest([proof.parent.as_bytes(),proof.head.as_bytes(),s.workspace.as_bytes(),leaf.as_bytes()].concat()));
        let identity=dto::Identity{task:&s.task,workspace:&s.workspace,principal:&s.owner};
        let selected=dto::Selection{identity,repo_seal:&tok,path:leaf,parent:&proof.parent,head:&s.head};
        let retained=dto::Retained{identity,status:&row.status,paths:&[leaf],truncated:false,head:&s.head,heads:&[&s.head]};
        let pair=dto::PairKey{repo_seal:&tok,path:&proof.path,parent:&proof.parent,head:&proof.head,
            base_blob:proof.base.as_ref().map(|base| base.blob.as_str()),child_blob:&proof.child_blob};
        let capture=dto::Captured{
            pair,head_parents:&[&proof.parent],
            base:proof.base.as_ref().map(|base| dto::Blob{mode:"100644",sha256:&base.sha256,bytes:base.content.as_bytes()}),
            child:dto::Blob{mode:"100644",sha256:&proof.sha256,bytes:proof.content.as_bytes()},
            stat:dto::Stat{pair,status:if proof.base.is_some() {"M"} else {"A"},
                additions:proof.additions,deletions:proof.deletions},
        };
        let views=dto::project(selected,retained,capture).map_err(|_|CLOSED)?;
        changed_statuses.insert(leaf.to_owned(), views.index["changedFileStatuses"][leaf].clone());
        if index.is_none() { index = Some(views.index); }
        if diffs.insert(leaf.to_owned(), views.diff).is_some() { return Err(CLOSED); }
        }
        if diffs.len() != leaves.len() { return Err(CLOSED); }
        let mut index = index.ok_or(CLOSED)?;
        if leaves.len() == 2 {
            index["files"] = json!(leaves);
            index["changedFiles"] = json!(leaves);
            index["fileCount"] = json!(leaves.len());
            index["changedFileCount"] = json!(leaves.len());
            index["changedFileStatuses"] = Value::Object(changed_statuses);
        }
        if !history.still_closed() || !git.still_current()
            || policies.iter().any(|policy| !policy.still_current()) { return Err(CLOSED); }
        Ok(Self{
            selected:Arc::new(s), history:history.clone(),
            replies:Arc::new(ReplyPair{index,diffs}),
            admission:Arc::new(move ||policies.iter().all(|policy| policy.still_current()) && git.still_current()),
        })
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    fn selected()->CommittedSelection{
        CommittedSelection{task:"only-task".into(),workspace:"Demo".into(),owner:"A".repeat(43),
            file:"owner note.txt".into(),second_file:None,head:"f".repeat(40)}
    }
    #[test]
    fn only_exact_selected_file_and_task_parameters_are_admitted() {
        let s=selected();
        assert_eq!(accept(Some("task=only-task"),&s,false),Ok(None));
        for raw in ["task=only-task&file=owner+note.txt","file=owner%20note.txt&task=only-task"] {
            assert_eq!(accept(Some(raw),&s,true),Ok(Some(s.file.clone())));
        }
        for raw in ["task=sibling&file=owner+note.txt","file=../owner+note.txt&task=only-task",
            "task=only-task&file=owner+note.txt&owner=changed","task=only-task&file=owner+note.txt&task=only-task",
            "task=only-task&file=owner+note.txt&repo=.", "file=%", "file=%GG",
            "file=owner%81note.txt&task=only-task","file=owner%2520note.txt&task=only-task"] {
            assert!(accept(Some(raw),&s,true).is_err(),"{raw}");
        }
        assert_eq!(accept(None,&s,true),Err("task and file are required."));
        assert_eq!(accept(None,&s,false),Err("task is required."));
        assert!(accept(Some("task=only-task&file=owner+note.txt"),&s,false).is_err());
    }
}
