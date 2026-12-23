//! One-shot installed Exec. The existing service owns Work, its mutation
//! journal, the detached session, cgroup and stream storage. It never runs the
//! user command on this path. Only this owner constructs and starts that child.
//! stdin/stdout/stderr are byte streams: neither input nor command output can
//! be mistaken for a private control frame (fd 3, close-on-exec).
use super::{
    InstalledAction, InstalledPreparedAction, InstalledPreparedScope, InstalledRequest,
    InstalledTool, InstalledTransport, WorkPhase, serve_frame,
};
use crate::{live_read::open_live_profile, workspace};
use relai_config_domain::{ConfigLocation, config::trim};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            fs::MetadataExt,
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

mod commit_command;
mod edit_patch;
mod git_child;
mod push_worktree;

const DENIED: &str = "NATIVE_EXEC_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MAX_CONTROL: u64 = 32 * 1024 * 1024;

// This is a host-only projection, never the public argument map. The sender
// has completed authentication, first binding and mutation queue admission.
// The Rust owner neither opens a second Work writer nor replaces the queue.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    workspace: String,
    work_id: Option<String>,
    command: Option<String>,
    executable: Option<String>,
    #[serde(default)]
    argv: Vec<String>,
    cwd: String,
    container_image: Option<String>,
    host: Grant,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    workspace_alias: String,
    work_id: Option<String>,
    clear_revision: Option<u64>,
    root_identity: [String; 2],
    cwd_identity: [String; 2],
    environment: BTreeMap<String, String>,
    shell: Option<String>,
    git: Option<Git>,
    volume: Option<String>,
    deadline_at_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Git {
    executable: String,
    hooks_path: PathBuf,
}

fn identity(file: &File) -> Result<[String; 2], &'static str> {
    let stat = file.metadata().map_err(|_| DENIED)?;
    if !stat.is_dir() {
        return Err(DENIED);
    }
    Ok([stat.dev().to_string(), stat.ino().to_string()])
}

fn directory(root: &Path, raw: &str) -> Result<PathBuf, &'static str> {
    // As in the public cwd contract, collapse lexical components before
    // following in-tree links and then check the canonical destination too.
    let mut path = root.to_path_buf();
    for component in Path::new(trim(raw)).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => path.push(name),
            Component::ParentDir if path != root => {
                path.pop();
            }
            _ => return Err(INVALID),
        }
    }
    let actual = fs::canonicalize(path).map_err(|_| DENIED)?;
    if !actual.starts_with(root) || !actual.is_dir() {
        return Err(DENIED);
    }
    Ok(actual)
}

// Separate private shape: only an already-selected checksText line is
// eligible for the 100k limit. It cannot supply argv, an executable, a
// login shell, Git overrides or an isolated image. Ordinary Exec and the
// existing Diagnostics argv path retain their exact 20k limit.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckUnit {
    action: String,
    coordinator: String,
    position: u32,
    candidate_count: u32,
    text: bool,
    command: String,
    workspace: String,
    work_id: Option<String>,
    cwd: String,
    host: Grant,
}

impl CheckUnit {
    fn admitted(self) -> Result<Request, &'static str> {
        if self.action != "checks-unit"
            || !super::uuid(&self.coordinator)
            || self.position >= self.candidate_count
            || trim(&self.command).is_empty()
            || self.command == "git"
        {
            return Err(INVALID);
        }
        let request = Request {
            workspace: self.workspace,
            work_id: self.work_id,
            command: None,
            executable: Some("/bin/sh".to_owned()),
            argv: vec!["-c".to_owned(), self.command],
            cwd: self.cwd,
            container_image: None,
            host: self.host,
        };
        request.check_argv(if self.text { 100_000 } else { 20_000 })?;
        Ok(request)
    }
}

impl Request {
    fn check(&self) -> Result<(), &'static str> {
        self.check_argv(20_000)
    }

    fn check_argv(&self, arg_limit: usize) -> Result<(), &'static str> {
        let host = &self.host;
        if self.workspace != host.workspace_alias
            || self.workspace.is_empty()
            || self.work_id != host.work_id
            || self.work_id.is_some() != host.clear_revision.is_some()
            || self.work_id.as_deref().is_some_and(|w| trim(w).is_empty())
            || self.container_image.is_some() != host.volume.is_some()
            || (self.container_image.is_some() && self.work_id.is_none())
            || self.command.is_some() == self.executable.is_some()
            || self.command.is_some() != host.shell.is_some()
            || (self.executable.as_deref() == Some("git") && self.container_image.is_none())
                != host.git.is_some()
        {
            return Err(DENIED);
        }
        let valid = |s: &str, n| !s.contains('\0') && s.encode_utf16().count() <= n;
        if self
            .command
            .as_deref()
            .is_some_and(|s| !valid(s, 20_000) || trim(s).is_empty() || !self.argv.is_empty())
            || self
                .executable
                .as_deref()
                .is_some_and(|s| !valid(s, 1_000) || trim(s).is_empty())
            || self.argv.len() > 100
            || self.argv.iter().any(|s| !valid(s, arg_limit))
            || host.environment.iter().any(|(k, v)| {
                k.is_empty()
                    || k.contains(['=', '\0'])
                    || matches!(k.as_str(), "NODE_OPTIONS" | "ELECTRON_RUN_AS_NODE")
                    || v.contains('\0')
            })
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn plan(&self, relative: &str) -> Result<Command, &'static str> {
        let executable = self.executable.as_deref().map(trim);
        let mut cmd = if let Some(image) = self.container_image.as_deref() {
            let volume = self.host.volume.as_deref().ok_or(DENIED)?;
            let suffix = volume.strip_prefix("relai-isolated-").ok_or(DENIED)?;
            if suffix.len() != 32
                || !suffix
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || !image
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                || image.len() > 200
                || image.contains("..")
                || !image
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:/@-".contains(&b))
                || relative.contains([':', '\\'])
                || relative.starts_with('/')
                || (!relative.is_empty()
                    && relative.split('/').any(|s| matches!(s, "." | ".." | "")))
            {
                return Err("ISOLATION_INVALID_CWD");
            }
            let cwd = if relative.is_empty() {
                "/workspace".into()
            } else {
                format!("/workspace/{relative}")
            };
            let mut cmd = Command::new("docker");
            cmd.args([
                "run",
                "--rm",
                "--network",
                "none",
                "--read-only",
                "--cap-drop",
                "ALL",
                "--security-opt",
                "no-new-privileges",
                "--tmpfs",
                "/tmp:rw,nosuid,nodev",
                "--mount",
                &format!("type=volume,source={volume},target=/workspace"),
                "--workdir",
                &cwd,
                "--entrypoint",
            ]);
            if let Some(command) = &self.command {
                cmd.args(["/bin/sh", image, "-c", command]);
            } else {
                cmd.arg(executable.ok_or(INVALID)?)
                    .arg(image)
                    .args(&self.argv);
            }
            cmd
        } else if let Some(command) = &self.command {
            let shell = self.host.shell.as_deref().ok_or(DENIED)?;
            let mut cmd = Command::new(shell);
            cmd.args(["-lc", trim(command)]);
            cmd
        } else if let Some(git) = &self.host.git {
            if !git.hooks_path.is_absolute() {
                return Err(DENIED);
            }
            let mut cmd = Command::new(&git.executable);
            cmd.args([
                "-c",
                &format!("core.hooksPath={}", git.hooks_path.display()),
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "tag.gpgSign=false",
                "-c",
                "push.gpgSign=false",
            ])
            .args(&self.argv);
            cmd
        } else {
            let mut cmd = Command::new(executable.ok_or(INVALID)?);
            cmd.args(&self.argv);
            cmd
        };
        cmd.env_clear()
            .envs(&self.host.environment)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        Ok(cmd)
    }

    fn launch(
        &self,
        config: &Value,
        admission: Option<&push_worktree::Admission>,
        started: &mut dyn FnMut() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.launch_with_git_unit(config, admission, None, None, started)
    }

    #[cfg(test)]
    fn launch_with_patch(
        &self,
        config: &Value,
        admission: Option<&push_worktree::Admission>,
        patch: Option<&edit_patch::Admission>,
        started: &mut dyn FnMut() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        self.launch_with_git_unit(config, admission, patch, None, started)
    }

    fn launch_with_git_unit(
        &self,
        config: &Value,
        admission: Option<&push_worktree::Admission>,
        patch: Option<&edit_patch::Admission>,
        commit: Option<&commit_command::Admission>,
        started: &mut dyn FnMut() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let selected = workspace::resolve(config, &self.workspace).map_err(|_| DENIED)?;
        let root = File::open(&selected.root).map_err(|_| DENIED)?;
        let cwd_path = directory(&selected.root, &self.cwd)?;
        let cwd = File::open(&cwd_path).map_err(|_| DENIED)?;
        if selected.alias != self.workspace
            || identity(&root)? != self.host.root_identity
            || identity(&cwd)? != self.host.cwd_identity
        {
            return Err(DENIED);
        }
        let relative = cwd_path
            .strip_prefix(&selected.root)
            .map_err(|_| DENIED)?
            .to_str()
            .ok_or(DENIED)?;
        let mut command = self.plan(relative)?;
        let launch_dir = if self.container_image.is_some() {
            root
        } else {
            cwd
        };
        // The command and its bounded Git routing probes use the same cwd
        // descriptor; Command's pre_exec closure keeps it alive through wait.
        let cwd_fd = launch_dir.as_raw_fd();
        // Do not create a second session. The authenticated service already
        // persisted its own group leader and attached the delegated cgroup.
        // The only pathname used as cwd is the descriptor held just above.
        // SAFETY: fchdir is async-signal-safe. The file is owned by the
        // closure and remains valid until exec; no allocation on success.
        unsafe {
            command.pre_exec(move || {
                if libc::fchdir(launch_dir.as_raw_fd()) == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
        }
        if self.host.deadline_at_ms.is_some_and(|deadline| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(true, |now| now.as_millis() >= u128::from(deadline))
        }) {
            return Err("TIMEOUT");
        }
        if let Some(patch) = patch {
            // The Rust descriptor will still be the child's working directory;
            // do not authorize stale paths against a replaced pathname.
            if identity(&File::open(&selected.root).map_err(|_| edit_patch::STALE)?)?
                != self.host.root_identity
            { return Err(edit_patch::STALE); }
            patch.bind(&mut command, &selected.root)?;
        }
        // Ready/Go has been matched and the parent already holds the process
        // lease. The index owner now compares the Git-derived directory and
        // its held lock before any mutating Git child.
        if let Some(commit) = commit {
            commit.bind(self, &mut command, cwd_fd)?;
            if identity(&File::open(&selected.root).map_err(|_| DENIED)?)?
                != self.host.root_identity
            {
                return Err(DENIED);
            }
            if self.host.deadline_at_ms.is_some_and(|deadline| SystemTime::now()
                .duration_since(UNIX_EPOCH).map_or(true, |now| now.as_millis() >= u128::from(deadline)))
            {
                return Err("TIMEOUT");
            }
        }
        started()?;
        if let Some(admission) = admission {
            return admission.observe(command, self, &selected.root);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                return Ok(json!({"ok":false,"executed":false,"errorCode":"PROCESS_SPAWN_FAILED"}));
            }
        };
        let status = child.wait().map_err(|_| "PROCESS_TERMINATION_UNCERTAIN")?;
        if let Some(commit) = commit {
            commit.verify_after(self, cwd_fd)?;
        }
        Ok(
            json!({"ok":true, "executed":true, "exitCode":status.code().unwrap_or(-1),
            "signal":status.signal(), "commandSucceeded":status.success()}),
        )
    }
}

fn prepare(request: InstalledRequest) -> Result<InstalledAction, &'static str> {
    let mut admission = None;
    let mut patch = None;
    let mut commit = None;
    let exec = match request {
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("commit-command") =>
        {
            let (exec, owned) = commit_command::admit(Value::Object(arguments), io::stdin().lock())?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("draft-diff") =>
        {
            let (exec, owned) = commit_command::admit_draft_diff(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("push-remotes") =>
        {
            let (exec, owned) = commit_command::admit_push_remotes(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("push-urls") =>
        {
            let (exec, owned) = commit_command::admit_push_urls(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("push-ref") =>
        {
            let (exec, owned) = commit_command::admit_push_ref(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("push-command") =>
        {
            let (exec, owned) = commit_command::admit_push(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("draft-ref") =>
        {
            let (exec, owned) = commit_command::admit_draft_ref(Value::Object(arguments))?;
            commit = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. } => {
            let (exec, probe) = push_worktree::admit(Value::Object(arguments))?;
            admission = Some(probe);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Edit, arguments, .. }
            if arguments.get("action").and_then(Value::as_str) == Some("edit-worktree") =>
        {
            let (exec, probe) = push_worktree::admit_edit(Value::Object(arguments))?;
            admission = Some(probe);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Edit, arguments, .. }
            if arguments.get("action").and_then(Value::as_str).is_some_and(edit_patch::admitted_action) =>
        {
            let (exec, owned) = edit_patch::admit(Value::Object(arguments), io::stdin().lock())?;
            patch = Some(owned);
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Exec, arguments, .. } => {
            let exec: Request = serde_json::from_value(Value::Object(arguments)).map_err(|_| INVALID)?;
            exec.check()?;
            exec
        }
        InstalledRequest::Call { tool: InstalledTool::Validate, arguments, .. } => {
            let unit: CheckUnit = serde_json::from_value(Value::Object(arguments)).map_err(|_| INVALID)?;
            unit.admitted()?
        }
        _ => return Err(DENIED),
    };
    let location = ConfigLocation::from_process().map_err(|_| DENIED)?;
    let profile = open_live_profile(&location)?;
    if !profile.config()["workspaces"]
        .as_object()
        .is_some_and(|rows| rows.contains_key(&exec.workspace))
    {
        return Err("WORKSPACE_NOT_CONFIGURED");
    }
    let scope = InstalledPreparedScope {
        workspace_alias: exec.workspace.clone(),
        work_id: exec.work_id.clone(),
        work_phase: if exec.work_id.is_some() {
            WorkPhase::Active
        } else {
            WorkPhase::Independent
        },
        clear_revision: exec.host.clear_revision,
    };
    Ok(InstalledAction::Ready(InstalledPreparedAction {
        scope,
        execute: Box::new(move |_, started| {
            // Work mutations stay on the single lease-holding service writer.
            // Never repeat a command after a failed post-effect profile check.
            let mut observed = None;
            let result = profile.with_verified_state(|_, _, config| {
                let mut signal = || started.started();
                observed = Some(if patch.is_some() || commit.is_some() {
                    exec.launch_with_git_unit(config, None, patch.as_ref(), commit.as_ref(), &mut signal)?
                } else {
                    exec.launch(config, admission.as_ref(), &mut signal)?
                });
                Ok(())
            });
            match (observed, result) {
                (Some(value), Ok(())) => Ok(value),
                (Some(_), Err(_)) if admission.is_some() => Err("NATIVE_PROFILE_CHANGED"),
                (Some(mut value), Err(_)) => {
                    value["ok"] = json!(false);
                    value["errorCode"] = json!("NATIVE_PROFILE_CHANGED");
                    Ok(value)
                }
                (None, Err(error)) => Err(error),
                (None, Ok(())) => Err(DENIED),
            }
        }),
    }))
}

// Only the connected parent control socket is ever used to drive Go. The
// child command must never inherit a descriptor capable of writing receipts.
fn parent_socket() -> io::Result<UnixStream> {
    let fd = 3;
    let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut n = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt initializes the correctly sized ucred on success;
    // these calls examine only this process's startup descriptors/identity.
    unsafe {
        if libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            peer.as_mut_ptr().cast(),
            &mut n,
        ) != 0
            || n as usize != std::mem::size_of::<libc::ucred>()
            || libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0
        {
            return Err(io::Error::other(DENIED));
        }
        let peer = peer.assume_init();
        if peer.pid != libc::getppid()
            || peer.uid != libc::geteuid()
            || libc::getpid() != libc::getpgrp()
            || libc::getsid(0) != libc::getpid()
        {
            return Err(io::Error::other(DENIED));
        }
        // The installed owner now takes sole ownership of this fd.
        Ok(UnixStream::from_raw_fd(fd))
    }
}

pub fn serve(role: InstalledTransport) -> Result<(), Box<dyn std::error::Error>> {
    let mut output = parent_socket()?;
    let mut input = BufReader::new(output.try_clone()?);
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_CONTROL + 1)
        .read_until(b'\n', &mut bytes)?;
    if n as u64 > MAX_CONTROL || !bytes.ends_with(b"\n") {
        return Err(DENIED.into());
    }
    serve_frame(
        &mut input,
        &mut output,
        role,
        |_, _, request| prepare(request).unwrap_or_else(|err| InstalledAction::Complete(Err(err))),
        bytes,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn admitted() -> Request {
        serde_json::from_value(json!({
            "workspace":"test", "executable":"printf", "argv":["%s","$x * ' ; |\n"], "cwd":".",
            "host":{"workspaceAlias":"test","rootIdentity":["1","2"],"cwdIdentity":["1","2"],"environment":{}}
        })).unwrap()
    }

    #[test]
    fn checks_text_is_only_accepted_on_the_separate_admitted_shape() {
        let mut direct = admitted();
        direct.executable = Some("/bin/sh".to_owned());
        direct.argv = vec!["-c".to_owned(), "x".repeat(20_001)];
        assert!(direct.check().is_err());
        let unit = |text, size, position| {
            serde_json::from_value::<CheckUnit>(json!({
                "action":"checks-unit","coordinator":"01234567-89ab-cdef-0123-456789abcdef",
                "position":position,"candidateCount":1,"workspace":"test","cwd":".",
                "text":text,"command":"x".repeat(size),
                "host":{"workspaceAlias":"test","rootIdentity":["1","2"],"cwdIdentity":["1","2"],"environment":{}}
            })).unwrap().admitted()
        };
        assert!(unit(false, 20_001, 0).is_err());
        assert!(unit(true, 100_001, 0).is_err());
        assert!(unit(true, 10, 1).is_err());
        let allowed = unit(true, 100_000, 0).unwrap();
        let command = allowed.plan("").unwrap();
        assert_eq!(command.get_program(), "/bin/sh");
        assert_eq!(command.get_args().next().unwrap(), "-c");
        assert!(allowed.check().is_err());
    }

    #[test]
    fn mode_scope_environment_and_argv_are_strict() {
        let mut request = admitted();
        request.check().unwrap();
        let cmd = request.plan("").unwrap();
        assert_eq!(cmd.get_program(), "printf");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["%s", "$x * ' ; |\n"]);
        request.command = Some("printf ok".to_owned());
        assert!(request.check().is_err());
        request.command = None;
        request.host.workspace_alias = "other".to_owned();
        assert!(request.check().is_err());
        request.host.workspace_alias = "test".to_owned();
        request.host.work_id = Some("unmatched".to_owned());
        assert!(request.check().is_err());
        request.host.work_id = None;
        request
            .host
            .environment
            .insert("NODE_OPTIONS".to_owned(), "invalid".to_owned());
        assert!(request.check().is_err());
    }

    #[test]
    fn relative_cwd_rejects_escape_and_outward_link() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("child")).unwrap();
        symlink(".", root.join("alias")).unwrap();
        symlink(temp.path(), root.join("outside")).unwrap();
        assert_eq!(directory(&root, "alias/child/..").unwrap(), root);
        assert!(directory(&root, "outside").is_err());
        assert!(directory(&root, "../project").is_err());
        assert!(directory(&root, "/").is_err());
    }

    #[test]
    fn git_keeps_the_service_hooks_and_signing_policy() {
        let mut request = admitted();
        request.executable = Some("git".to_owned());
        assert!(request.check().is_err());
        request.host.git = Some(Git {
            executable: "/usr/bin/git".to_owned(),
            hooks_path: "/private/disabled".into(),
        });
        request.check().unwrap();
        let cmd = request.plan("").unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/git");
        let args = cmd.get_args().collect::<Vec<_>>();
        assert_eq!(
            args[..10],
            [
                "-c",
                "core.hooksPath=/private/disabled",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "tag.gpgSign=false",
                "-c",
                "push.gpgSign=false"
            ]
        );
    }

    #[test]
    fn isolation_requires_work_and_uses_only_the_held_volume() {
        let mut request = admitted();
        request.container_image = Some("local:test".into());
        request.host.volume = Some("relai-isolated-00000000000000000000000000000000".into());
        assert!(request.check().is_err());
        request.work_id = Some("current".into());
        request.host.work_id = request.work_id.clone();
        request.host.clear_revision = Some(2);
        request.check().unwrap();
        let cmd = request.plan("subdir").unwrap();
        let args = cmd
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(
            args.contains(&"none")
                && args.contains(&"--read-only")
                && args.contains(&"/workspace/subdir")
        );
        assert!(!args.iter().any(|s| s.contains("type=bind")));
        assert!(request.plan("../outside").is_err());
        request.host.volume = Some("not-owned".into());
        assert!(request.plan("").is_err());
    }
}
